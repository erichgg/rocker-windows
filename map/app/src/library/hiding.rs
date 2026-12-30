//! The whole Library, worked by a test with no window. A chat and a report turn private while it's open, and no name of
//! theirs may stay: not on the page, not on the other pages, and not on the way back or forward. And every number on it is
//! clicked, to see that it says how many there are. Everything here is made up.

use super::db::Db;
use super::*;
use crate::load::{Before, grow};
use crate::quiet::{Jobs, NoScreen, NoWindow};
use crate::{Book as Row, Mark as Find};
use collect::{Map, Thing};
use slint::Model;
use std::time::Instant;

const CHILD: &str = "PC_MAP_HIDING_TEST";
const TABLES: &str = "
    create table pieces(id integer primary key, kind text, title text, answer text, subject text, project text, path text, written integer, changed integer, words integer, pictures integer, copies integer, made_in text, private integer, gone integer, aside integer);
    create table uses(piece integer, at integer, how text, chat text, chat_title text, helper integer, tool text, sure integer);
    create table searches(at integer, words text, chat text, results integer, opened integer);
    create table finds(id text primary key, piece integer, text text, state text, why text, \"where\" text);
    create table steps(name text, last_ran integer, count_today integer, waiting integer, fault text);
    create table about(uses_from integer, made integer, runs_complete integer, subjects_ready integer, answers_ready integer, starts_complete integer, private_ready integer, unread integer, uses_ready integer);";

/// A file where report 2 and the chat that wrote report 1 show, or don't. The hidden report still has its name in it, which
/// the real file never does, so this also says the Library doesn't lean on that.
fn file(p: &Path, dir: &Path, made: i64, report: &str, chat: &str) {
    let t = crate::load::now() - 600;
    let d = dir.to_string_lossy().replace('\\', "/");
    let of = |id: i32, title: &str, by: &str, private: i32, gone: bool| if gone { String::new() } else { format!("insert into pieces values({id},'research','{title}','The answer to {title}.','Boats','Harbor','{d}/{id}.md',{},{},40,0,1,'{by}',{private},0,0);", t - id as i64, t) };
    let used = |id: i32, by: &str, name: &str| format!("insert into uses values({id},{t},'opened','{by}','{name}',0,'Claude',1);");
    let hid = match chat { "shows" => "Zebra chat", "private" => data::HIDDEN, _ => "" };
    let mut sql = format!("{TABLES} insert into about values({t},{made},1,1,1,1,1,0,1);");
    sql += &of(1, "Plain masts", "chat:made-up:hid", 0, false);
    sql += &of(2, "Zebra report", "chat:made-up:open", (report == "private") as i32, report == "gone");
    sql += &of(3, "Plain ropes", "chat:made-up:open", 0, false);
    for id in 1..=3 { sql += &used(id, "chat:made-up:open", "Shelf builder"); if !hid.is_empty() { sql += &used(id, "chat:made-up:hid", hid) } }
    sql += &format!("insert into searches values({t},'plain masts','chat:made-up:hid',3,2);");
    sql += "insert into finds values('a',2,'Zebra find','to decide','Zebra why','');";
    // The real file blanks a private report's uses. One is blanked here and one isn't, and both still count.
    if report == "private" { sql += "update uses set at=0, how='', chat='', chat_title='', tool='' where piece=2 and chat='chat:made-up:open';" }
    sql += &cleared(dir);
    let part = p.with_extension("part");
    let _ = std::fs::remove_file(&part);
    Db::make(&part, &sql);
    std::fs::rename(part, p).unwrap();
}

/// Each piece with a file gets the hash of what's in it now, as if somebody had just read it.
fn cleared(dir: &Path) -> String {
    let mut sql = "alter table pieces add column sha256 text;".to_owned();
    for id in 1..=5 { if let Some(h) = data::sha(&dir.join(format!("{id}.md"))) { sql += &format!("update pieces set sha256='{h}' where id={id};") } }
    sql
}

/// Every word the Library's pages hold, on the one that shows and on the others.
fn words(p: &Page) -> String {
    fn row(b: &Row) -> String { format!("{b:?} {}{}", b.bits.iter().map(|b| b.t.to_string()).collect::<String>(), b.say.iter().map(|b| b.t.to_string()).collect::<String>()) }
    fn all<T: std::fmt::Debug + 'static>(m: ModelRc<T>) -> String { m.iter().map(|x| format!("{x:?}\n")).collect() }
    let rows = |m: ModelRc<Row>| m.iter().map(|b| row(&b) + "\n").collect::<String>();
    let marks = |m: ModelRc<Find>| all(m);
    let mut s = String::new();
    for c in p.get_columns().iter() { for h in c.shelves.iter() { s += &format!("{} {} {}\n{}", h.name, h.page, row(&h.lead), rows(h.rows.clone())) } }
    for m in [p.get_list(), p.get_like(), p.get_beside(), p.get_used(), p.get_starts(), p.get_never()] { s += &rows(m) }
    for m in [p.get_finds_decide(), p.get_finds_in(), p.get_finds_down(), p.get_all_finds(), p.get_marks(), p.get_trail()] { s += &marks(m) }
    for m in [p.get_facts(), p.get_figures(), p.get_lost()] { s += &all(m) }
    for m in [p.get_full(), p.get_index_fault(), p.get_list_name(), p.get_list_empty(), p.get_note(), p.get_made_in(), p.get_back_to(), p.get_beside_name(), p.get_page_trouble(), p.get_used_line(), p.get_last_open_by(), p.get_used_name(), p.get_asked(), p.get_typed(), p.get_trouble()] { s += &m; s.push('\n') }
    s += &format!("{:?}{}{}",p.get_research_detail(), all(p.get_research_rows()), all(p.get_alternatives()));
    s + &all(p.get_openers()) + &p.get_list_note() + &p.get_open_last() + &p.get_open_head() + &row(&p.get_book()) + &row(&p.get_last_open()) + &all(p.get_who()) + &all(p.get_places()) + &all(p.get_all_places()) + &all(p.get_chips()) + &all(p.get_options()) + &all(p.get_navigation()) + &all(p.get_said()) + &all(p.get_parts()) + &all(p.get_tops())
}

/// What the Library keeps itself, for the page, for going back, and for going forward.
fn kept(l: &Library) -> String {
    format!("{:?} {:?} {:?}", l.note.0, l.found.words, [&l.here].into_iter().chain(&l.back).chain(&l.ahead).map(|h| (h.chat.clone(), h.typed.clone())).collect::<Vec<_>>())
}

struct Stand { win: Rc<NoWindow>, ui: Main, jobs: Jobs, quiet: u64, _app: Rc<RefCell<App>> }
impl Stand {
    /// The Library, open, beside a map that knows the chat by its name all along: a name can't come back from there either.
    fn new(quiet: u64) -> Stand { Stand::beside(quiet, &[]) }
    /// The same, beside a map that has these projects too.
    fn beside(quiet: u64, more: &[&str]) -> Stand {
        ONLY_LOOK.store(true, Relaxed);
        let time = crate::load::now();
        let thing = |id: &str, parent: &str, name: &str, kind, state| Thing { id: id.into(), parent: (!parent.is_empty()).then(|| parent.into()), kind, state, name: name.into(), proof: "sample", source: "fixture".into(), time, facts: vec![] };
        let map = Map {
            version: 1, time, privacy_digest: None, sources: Default::default(), links: Default::default(), counts: Default::default(), homes: Default::default(), paths: Default::default(),
            things: [thing("pc", "", "PC", "pc", "snapshot"), thing("projects", "pc", "Projects", "area", "area"), thing("Harbor", "projects", "Harbor", "project", "unknown"), thing("chat:made-up:hid", "Harbor", "Zebra chat", "chat", "idle")].into_iter()
                .chain(more.iter().map(|n| thing(n, "projects", n, "project", "unknown"))).collect::<Vec<_>>().into(),
        };
        let tree = grow(&map, &mut Before::default());
        // What's checked here is words, so with `FILM_SOFT=1` it leaves the graphics card alone.
        let card = if std::env::var_os("FILM_SOFT").is_some() { crate::gpu::Card::software() } else { crate::gpu::Card::open() };
        if std::env::var_os("LIBRARY_SIX_SHOT").is_some() {
            let adapter = card.adapter.get_info();
            let hardware = std::env::var("FINISH_CARD").as_deref() == Ok("1");
            assert_eq!(hardware, adapter.device_type != crate::wgpu::DeviceType::Cpu);
            println!("checked renderer {:?} {:?}", adapter.device_type, adapter.backend);
        }
        let win = NoWindow::new(slint::platform::femtovg_renderer::FemtoVGWGPURenderer::new(card.instance.clone(), card.device.clone(), card.queue.clone()).unwrap());
        let jobs = Jobs::default();
        slint::platform::set_platform(Box::new(NoScreen(win.clone(), jobs.clone()))).unwrap();
        let finder = crate::find::Finder::new(&tree);
        let app = App::new(crate::gpu::Gpu::new(&card.device, &card.queue, (1040, 800)), tree, finder, Default::default(), Arc::new(|| {}));
        let (ui, _app) = crate::app::stage(app);
        // Shown on a stand-in for the screen, so what waits for a window that's up runs as it does for him.
        ui.show().unwrap();
        let s = Stand { win, ui, jobs, quiet, _app };
        s.settle();
        switch(&s.ui, true);
        s.settle();
        s
    }
    fn page(&self) -> Page<'_> { self.ui.global::<Page>() }
    /// Until there's nothing left to do.
    fn settle(&self) {
        let (mut quiet, end) = (Instant::now(), Instant::now() + Duration::from_secs(20));
        while quiet.elapsed() < Duration::from_millis(self.quiet) || !ready() {
            assert!(Instant::now() < end, "still busy after 20 s");
            let v = std::mem::take(&mut *self.jobs.lock().unwrap());
            if !v.is_empty() { quiet = Instant::now() }
            for f in v { f() }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    fn clean(&self, at: &str) {
        let s = words(&self.page()) + &kept(&library().unwrap().borrow());
        assert!(!s.contains("Zebra"), "{at}: {}", s.lines().filter(|l| l.contains("Zebra")).map(|l| l.chars().take(400).collect::<String>()).collect::<Vec<_>>().join("\n"));
    }
}

/// Slint takes one stand-in for Windows in a whole process, so this runs in one of its own.
fn alone(name: &str, test: fn(&Path)) {
    if let Some(d) = std::env::var_os(CHILD) { return test(Path::new(&d)) }
    let dir = std::env::temp_dir().join(format!("pc-map-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut c = std::process::Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", &format!("library::hiding::{name}"), "--nocapture"]).env(CHILD, &dir).env("LOCALAPPDATA", &dir);
    // The numbers can be checked on a copy of the real file too, which PC_MAP_COUNT names.
    match std::env::var_os("PC_MAP_COUNT").filter(|_| name.contains("number")) { Some(f) => c.env("PC_MAP_KNOWLEDGE", f), None => c.env("PC_MAP_KNOWLEDGE", dir.join("knowledge.db")).env("USERPROFILE", &dir) };
    let out = c.output().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}\n{}", String::from_utf8_lossy(&out.stderr));
    for l in said.lines().filter(|l| l.starts_with("checked")) { println!("{l}") }
}

#[test]
fn what_turns_private_leaves_every_page_and_the_way_back() { alone("what_turns_private_leaves_every_page_and_the_way_back", hide) }
#[test]
fn opened_while_it_is_held_it_fills_in_by_itself() { alone("opened_while_it_is_held_it_fills_in_by_itself", held) }
#[test]
fn a_count_that_misses_some_says_at_least_and_new_ones_are_only_a_count() { alone("a_count_that_misses_some_says_at_least_and_new_ones_are_only_a_count", least) }
#[test]
fn only_its_name_shows_and_no_search_says_what_is_inside() { alone("only_its_name_shows_and_no_search_says_what_is_inside", name_only) }
#[test]
fn a_report_that_changes_while_he_reads_it() { alone("a_report_that_changes_while_he_reads_it", reading) }
#[test]
fn the_search_box_lets_go_when_a_report_opens() { alone("the_search_box_lets_go_when_a_report_opens", keys) }
#[test]
fn a_shelf_starts_with_something_to_read() { alone("a_shelf_starts_with_something_to_read", heads) }
#[test]
fn a_count_nobody_made_is_left_out() { alone("a_count_nobody_made_is_left_out", uncounted) }
#[test]
fn every_number_is_how_many_there_are() { alone("every_number_is_how_many_there_are", count) }

/// A report opened from the search box with Enter, or by a click on a row. Its own keys work, and so does "/" after it.
fn keys(dir: &Path) {
    use slint::platform::{Key, WindowEvent as W};
    for (n, t) in [(1, "Plain masts"), (2, "Zebra report"), (3, "Plain ropes")] { std::fs::write(dir.join(format!("{n}.md")), format!("# {t}\n\nAbout {t}.\n")).unwrap() }
    file(&dir.join("knowledge.db"), dir, crate::load::now() - 100, "shows", "shows");
    let s = Stand::new(60);
    let p = s.page();
    let press = |k: slint::SharedString| { for e in [W::KeyPressed { text: k.clone() }, W::KeyReleased { text: k }] { s.ui.window().dispatch_event(e) } s.settle() };
    let say = |t: &str| for c in t.chars() { press(c.into()) };
    for by_click in [false, true] {
        say("/plain");
        assert_eq!((p.get_page(), p.get_typed().as_str(), p.get_list().row_count(), p.get_typing()), (LIST, "plain", 2, true), "{by_click}");
        // Every real click is followed by a pass of the event loop, and that's when the box says it let go.
        if by_click { let i = p.get_list().row_data(0).unwrap().n; p.invoke_read(i); s.settle(); slint::platform::update_timers_and_animations() } else { press(Key::Return.into()) }
        assert_eq!(p.get_page(), READ, "{by_click}");
        // One Esc goes back to the search, as he left it, and Enter opens the report again.
        press(Key::Escape.into());
        assert_eq!((p.get_page(), p.get_typed().as_str(), p.get_list().row_count()), (LIST, "plain", 2), "Esc goes back: {by_click}");
        press(Key::Return.into());
        assert_eq!((p.get_page(), p.get_typing()), (READ, false), "{by_click}");
        let was = p.get_book().title;
        say("j");
        assert!(p.get_page() == READ && p.get_book().title != was, "J went on to the next: {by_click}");
        press(Key::Escape.into()); press(Key::Escape.into());
        p.invoke_go(SHELVES); s.settle();
        say("/ropes");
        assert_eq!((p.get_page(), p.get_typed().as_str(), p.get_list().row_count()), (LIST, "ropes", 1), "{by_click}");
        press(Key::Escape.into());
        p.invoke_go(SHELVES); s.settle();
    }
}

/// Changes the file and leaves its date and size as they were.
fn quietly(db: &Path, sql: &str) {
    let was = std::fs::metadata(db).unwrap();
    Db::make(db, sql);
    std::fs::File::options().write(true).open(db).unwrap().set_modified(was.modified().unwrap()).unwrap();
    let now = std::fs::metadata(db).unwrap();
    assert_eq!((now.modified().unwrap(), now.len()), (was.modified().unwrap(), was.len()));
}

#[test]
fn a_change_with_the_same_date_and_size_is_noticed() {
    alone("a_change_with_the_same_date_and_size_is_noticed", |dir| {
        let db = dir.join("knowledge.db");
        file(&db, dir, crate::load::now() - 100, "shows", "shows");
        let was = data::stamp();
        assert!(was.is_some() && was == data::stamp(), "nothing changed, so there's nothing to read again");
        quietly(&db, "update pieces set private=1 where id=2");
        assert_ne!(data::stamp(), was, "what's private now would stay up");
    });
}

/// What happens to a report while he's reading it. The file is changed and nothing else is, so it's the look that finds out.
fn reading(dir: &Path) {
    let db = dir.join("knowledge.db");
    for (n, t) in [(1, "Plain masts"), (2, "Zebra report"), (3, "Plain ropes")] { std::fs::write(dir.join(format!("{n}.md")), format!("# {t}\n\nAbout {t}.\n")).unwrap() }
    let made = crate::load::now() - 100;
    let hold = |n: i64, to: &str| { file(&db, dir, made + n, "shows", "shows"); Db::make(&db, &format!("update about set {to}")) };
    hold(0, "private_ready=1, answers_ready=1");
    let s = Stand::new(60);
    let p = s.page();
    let shows = |w: &str| words(&p).contains(w);
    let comes = |yes: &dyn Fn() -> bool| { let t = Instant::now(); while !yes() && t.elapsed() < Duration::from_secs(9) { slint::platform::update_timers_and_animations(); s.settle() } yes() };
    let gone = |what: &str| { assert_eq!((p.get_page(), p.get_columns().row_count()), (SHELVES, 0), "{what}"); s.clean(what); println!("checked: {what} cleared the report") };
    let open = |n: i64| {
        hold(n, "private_ready=1, answers_ready=1");
        read(); s.settle(); p.invoke_take_fresh(); s.settle();
        let i = library().unwrap().borrow().desk.books.at[&2];
        p.invoke_read(i as i32); s.settle();
        assert_eq!((p.get_page(), p.get_book().title.as_str(), shows("About Zebra report")), (READ, "Zebra report", true));
    };
    let mut wrong = vec![];
    // The report he has open turns private, goes, or is cleared as another version, while everything else stays as it was.
    let long_ago = || library().unwrap().borrow_mut().since = Instant::now().checked_sub(Duration::from_secs(60)).unwrap();
    for (i, (what, sql, why)) in [
        ("its row turned private", "update pieces set private=1 where id=2", "The report you had open is private now, so it was closed."),
        ("only its name may show", "update pieces set why_hidden='Name only: made up' where id=2", "The report you had open can't show its text any more, so it was closed."),
        ("its row went", "delete from pieces where id=2", "The report you had open isn't in the Library right now, so it was closed."),
        ("its file went", "update pieces set gone=1 where id=2", ""),
        ("a version that isn't on the disk", "update pieces set sha256='00' where id=2", ""),
    ].iter().enumerate() {
        open(30 + i as i64);
        Db::make(&db, "alter table pieces add column why_hidden text default ''");
        library().unwrap().borrow_mut().stamp = data::stamp();
        long_ago();
        let t = Instant::now();
        // The date is put back, as when both changes come within one step of the PC's clock. The size is the same already.
        quietly(&db, sql);
        let went = comes(&|| !shows("About Zebra report"));
        println!("checked: {what}: {}, {:.1} s, note “{}”, page says “{}”", if went { "off the page" } else { "still up" }, t.elapsed().as_secs_f32(), p.get_note(), p.get_page_trouble());
        if !went || t.elapsed() > Duration::from_secs(6) { wrong.push(format!("{what}, and it was up for {:.1} s", t.elapsed().as_secs_f32())); continue }
        if p.get_note() != *why || why.is_empty() && p.get_page_trouble().is_empty() { wrong.push(format!("{what}, and it said “{}” and “{}”", p.get_note(), p.get_page_trouble())) }
    }
    // The scan can close it with a file of its own, and then nothing in the database lets it open.
    let shut = db.with_file_name("knowledge.closed");
    let held = || p.get_trouble().starts_with("What's private in here is still being checked");
    open(36);
    long_ago();
    let t = Instant::now();
    std::fs::write(&shut, "").unwrap();
    if comes(&held) && t.elapsed() < Duration::from_secs(6) { gone("the closing file"); println!("checked: closed after {:.1} s", t.elapsed().as_secs_f32()) } else { wrong.push("the closing file left the report up".into()) }
    hold(37, "private_ready=1, answers_ready=1");
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(5) { slint::platform::update_timers_and_animations(); s.settle() }
    if !held() { wrong.push("a new database opened it while it was closed".into()) }
    std::fs::remove_file(&shut).unwrap();
    if !comes(&|| shows("Zebra report") && p.get_trouble().is_empty()) { wrong.push("it didn't open again".into()) }
    // Closed while the report he clicked is being read, and closed while he has the map up.
    let i = library().unwrap().borrow().desk.books.at[&2];
    p.invoke_read(i as i32);
    std::fs::write(&shut, "").unwrap();
    s.settle();
    if shows("About Zebra report") { wrong.push("a report came up after it was closed".into()) }
    std::fs::remove_file(&shut).unwrap();
    open(38);
    switch(&s.ui, false); s.settle();
    std::fs::write(&shut, "").unwrap();
    switch(&s.ui, true);
    if !held() || shows("Zebra") { wrong.push("the tab showed what was up before it was closed".into()) }
    s.settle();
    std::fs::remove_file(&shut).unwrap();
    // A read that was done just before it closed, handed over just after the page had cleared.
    open(39);
    hold(40, "private_ready=1, answers_ready=1");
    read();
    let end = Instant::now() + Duration::from_secs(9);
    while s.jobs.lock().unwrap().is_empty() { assert!(Instant::now() < end); std::thread::sleep(Duration::from_millis(1)) }
    let late = std::mem::take(&mut *s.jobs.lock().unwrap());
    std::fs::write(&shut, "").unwrap();
    switch(&s.ui, true);
    if !held() || shows("Zebra") { wrong.push("it didn't clear as he came back".into()) }
    for f in late { f() }
    if !held() || shows("Zebra") { wrong.push("a read from before it closed put the list back".into()) }
    s.settle();
    if !held() || shows("Zebra") { wrong.push("the list was back a moment later".into()) }
    std::fs::remove_file(&shut).unwrap();
    // An ordinary edit, read again and cleared: the new words come in, and he's still reading.
    open(41);
    long_ago();
    std::fs::write(dir.join("2.md"), "# Zebra report\n\nA line put in later.\n\nAbout Zebra report.\n").unwrap();
    Db::make(&db, &format!("update pieces set changed=changed+9000, sha256='{}' where id=2", data::sha(&dir.join("2.md")).unwrap()));
    if !comes(&|| shows("A line put in later")) { wrong.push("an ordinary edit didn't come in".into()) }
    if (p.get_page(), p.get_book().title.as_str(), p.get_note().as_str()) != (READ, "Zebra report", "") || !shows("About Zebra report") { wrong.push("an ordinary edit moved him".into()) }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Where he was in a report is found again in a newer version of it.
#[test]
fn the_library_keeps_his_place_in_a_newer_version() {
    let b = |s: &[&str]| s.iter().map(|t| page::Block::Code((*t).into())).collect::<Vec<_>>();
    let old = b(&["title", "one", "two", "three", "two"]);
    assert_eq!(place(&old, &old, 3), None);
    assert_eq!(place(&old, &b(&["title", "one", "two", "three", "two", "more"]), 3), None, "added below him");
    assert_eq!(place(&old, &b(&["title", "new", "newer", "one", "two", "three", "two"]), 3), Some((5, true)), "added above him");
    assert_eq!(place(&old, &b(&["title", "one", "two", "3", "two"]), 3), Some((2, false)), "his own part was changed");
    assert_eq!(place(&old, &b(&["title", "new", "one", "two", "three", "two"]), 4), Some((5, true)), "two alike, told apart by what is above them");
    assert_eq!(place(&old, &b(&["all new"]), 3), None);
    assert_eq!(place(&[], &old, 0), None);
    // A picture with no words, with another above it.
    let shot = |n: &str| page::Block::Picture(n.into(), String::new());
    let old = [b(&["title"]), vec![shot("a.png"), shot("b.png")], b(&["end"])].into_iter().flatten().collect::<Vec<_>>();
    let new = [b(&["title", "new"]), vec![shot("a.png"), shot("b.png")], b(&["end"])].into_iter().flatten().collect::<Vec<_>>();
    assert_eq!(place(&old, &new, 2), Some((3, true)), "a picture");
}

/// What stands at the head of a shelf can be read, however much more the others are used.
fn heads(dir: &Path) {
    let (db, t) = (dir.join("knowledge.db"), crate::load::now() - 60);
    let d = dir.to_string_lossy().replace('\\', "/");
    let all = [(1, "Name only boat", "Boats", 9), (2, "Changed boat", "Boats", 6), (3, "Plain boat", "Boats", 1), (4, "Quiet rope", "Ropes", 3), (5, "Spare rope", "Ropes", 0)];
    let mut sql = format!("{TABLES} alter table pieces add column why_hidden text; insert into about values({t},{t},1,1,1,1,1,0,1);");
    for (id, title, subject, uses) in all {
        let shut = id == 1 || id > 3;
        std::fs::write(dir.join(format!("{id}.md")), format!("# {title}\n\nAbout {title}.\n")).unwrap();
        sql += &format!("insert into pieces values({id},'research','{title}','','{subject}','Harbor','{}',{t},{t},40,0,1,'',0,0,0,'{}');", if shut { String::new() } else { format!("{d}/{id}.md") }, if shut { "Name only: its text mentions private things" } else { "" });
        for n in 0..uses { sql += &format!("insert into uses values({id},{},'opened','chat:made-up:a','Chat one',0,'Claude',1);", t - n) }
    }
    sql += &cleared(dir);
    sql += "update pieces set sha256='' where path='';";
    Db::make(&db, &sql);
    std::fs::write(dir.join("2.md"), "# Changed boat\n\nSomething else.\n").unwrap();
    let s = Stand::new(60);
    let p = s.page();
    p.invoke_go(SHELVES); s.settle();
    let shelf = |name: &str| p.get_columns().iter().flat_map(|c| c.shelves.iter().collect::<Vec<_>>()).find(|h| h.name == name).unwrap();
    let titles = |h: &Shelf| { let mut v: Vec<String> = h.rows.iter().map(|b| b.title.to_string()).collect(); v.sort(); v };
    // The first lines of each report are read on a thread of their own, which nothing else waits for.
    let end = Instant::now() + Duration::from_secs(9);
    while shelf("Boats").page.is_empty() && Instant::now() < end { s.settle() }
    let boats = shelf("Boats");
    assert_eq!((boats.lead.title.as_str(), boats.count), ("Plain boat", 3));
    assert!(boats.page.contains("About Plain boat"), "{}", boats.page);
    assert_eq!(titles(&boats), ["Changed boat"]);
    assert!(boats.more);
    // The list remains reachable, but even a shelf of only hidden names exposes none of them.
    let ropes = shelf("Ropes");
    assert_eq!((ropes.lead.n, ropes.pic, ropes.page.as_str(), ropes.count, ropes.more), (-1, -1, "", 2, true));
    assert!(titles(&ropes).is_empty());
}

/// A page with words and no pictures was counted. One with neither wasn't, and nothing is said of either.
fn uncounted(dir: &Path) {
    for (n, t) in [(1, "Plain masts"), (2, "Zebra report"), (3, "Plain ropes")] { std::fs::write(dir.join(format!("{n}.md")), format!("# {t}\n\nAbout {t}.\n")).unwrap() }
    let db = dir.join("knowledge.db");
    file(&db, dir, crate::load::now() - 100, "shows", "shows");
    Db::make(&db, "update pieces set words=0 where id=2");
    let s = Stand::new(60);
    let p = s.page();
    let facts = |id: i64| {
        let i = library().unwrap().borrow().desk.books.at[&id];
        p.invoke_go(SHELVES); s.settle(); p.invoke_read(i as i32); s.settle();
        assert_eq!(p.get_page(), READ);
        p.get_facts().iter().filter(|f| f.name == "Length" || f.name == "Pictures").map(|f| format!("{} {}", f.name, f.value)).collect::<Vec<_>>()
    };
    assert_eq!(facts(1), ["Length 40 words", "Pictures 0"]);
    assert!(facts(2).is_empty(), "{:?}", facts(2));
}

/// Uses the records miss, pieces nobody has read, and a chat whose title nobody has.
fn least(dir: &Path) {
    let db = dir.join("knowledge.db");
    for n in 1..=3 { std::fs::write(dir.join(format!("{n}.md")), format!("# Plain {n}\n\nWords.\n")).unwrap() }
    let made = crate::load::now() - 100;
    let mut n = 0;
    let mut put = |to: &str| { n += 1; file(&db, dir, made + n, "private", "shows"); Db::make(&db, &format!("update uses set chat_title='A chat, title not read yet, 28 Dec' where chat='chat:made-up:hid'; delete from uses where piece=3 and chat='chat:made-up:hid'; {to}")) };
    // A file from before the rule has no such count, and an empty one says nothing: both hold everything back.
    put("alter table about drop column unread");
    let s = Stand::new(60);
    let p = s.page();
    let again = || { read(); s.settle(); p.invoke_take_fresh(); s.settle() };
    assert!(p.get_trouble().starts_with("What's private"));
    put("update about set unread=null"); again();
    assert!(p.get_trouble().starts_with("What's private"));
    put("update about set unread=12, uses_ready=0; delete from uses where piece=3"); again();
    assert_eq!(p.get_trouble(), "");
    let at = |id: i64| library().unwrap().borrow().desk.books.at.get(&id).copied().unwrap() as i32;
    let new = p.get_options().iter().find(|l| l.what == NEW).unwrap();
    assert_eq!((new.name.as_str(), new.count), ("New, not read yet", 12));
    p.invoke_place(NEW, 0); s.settle();
    assert_eq!((p.get_page(), p.get_note().as_str()), (SHELVES, "Nothing about these shows until somebody has read them."));
    // Every count says it's the least, and one with none isn't called unused.
    let mut said = String::new();
    for id in 1..=3 { p.invoke_go(SHELVES); s.settle(); if id == 2 { p.invoke_place(ASIDE, 2) } else { p.invoke_read(at(id)); s.settle(); p.invoke_act("who".into()) } s.settle(); said += &format!("{}|{}\n", p.get_used_line(), words(&p)); if id == 1 {
        assert!(p.get_used_line().starts_with("Opened at least twice by at least 2 chats since "), "{}", p.get_used_line());
        let who: Vec<_> = p.get_who().iter().filter(|w| w.name == "A chat, title not read yet, 28 Dec").collect();
        assert_eq!((who.len(), who[0].chat.as_str()), (1, ""));
    } else if id == 2 { assert_eq!(p.get_used_line(), "Used at least 2 times.") } else { assert_eq!(p.get_used_line(), "No use is on record. The records miss some, so whether it's used isn't known.") } }
    for n in [USED, ORDER] { p.invoke_go(n); s.settle(); said += &words(&p); for h in p.get_homes().iter() { said += &format!("{h:?}") } said += &p.get_never_line() }
    for w in ["Never", "never", "not opened", "yesterday", "has been used"] { assert!(!said.contains(w), "{w}: {}", said.lines().find(|l| l.contains(w)).unwrap()) }
    assert!(p.get_figures().row_data(0).unwrap().value.starts_with("at least "));
    assert_eq!((p.get_never().row_count(), p.get_counted()), (1, false));
    assert_eq!(p.get_never().row_data(0).unwrap().title, "Plain ropes");
    assert!(p.get_never_line().contains("Some uses may be missing"));
    // The chat that wrote it is named the same way, and there's no way to it.
    p.invoke_go(SHELVES); s.settle(); p.invoke_read(at(1)); s.settle();
    assert_eq!((p.get_made_in().as_str(), p.get_has_chat()), ("A chat, title not read yet, 28 Dec", false));
    p.invoke_chat("chat:made-up:hid".into()); s.settle();
    assert_eq!(p.get_page(), READ);
    // The data alone turns plain counts on.
    put("update about set uses_ready=1"); again();
    p.invoke_act("who".into()); s.settle();
    assert!(p.get_used_line().starts_with("Opened twice by 2 chats since ") && p.get_counted());
    assert!(!p.get_options().iter().any(|l| l.what == NEW));
}

/// Started on a file that's held back. The file is changed and nothing else is: no key, no click, and no read asked for here.
fn held(dir: &Path) {
    let db = dir.join("knowledge.db");
    for (n, t) in [(1, "Plain masts"), (2, "Zebra report"), (3, "Plain ropes")] { std::fs::write(dir.join(format!("{n}.md")), format!("# {t}\n\nAbout {t}.\n")).unwrap() }
    let made = crate::load::now() - 100;
    let hold = |n: i64, to: &str| { let was = data::stamp(); file(&db, dir, made + n, "shows", "shows"); Db::make(&db, &format!("update about set {to}")); assert_ne!(was, data::stamp()) };
    hold(0, "private_ready=0, answers_ready=0");
    let s = Stand::new(60);
    let p = s.page();
    let held = || { assert!(p.get_trouble().starts_with("What's private in here is still being checked")); s.clean("held from the start"); assert_eq!(p.get_columns().row_count(), 0) };
    held();
    let wait = |yes: &dyn Fn() -> bool| { let t = Instant::now(); while !yes() { assert!(t.elapsed() < Duration::from_secs(9), "nothing came in 9 s"); slint::platform::update_timers_and_animations(); s.settle() } println!("checked: it came by itself after {:.1} s", t.elapsed().as_secs_f32()) };
    let shows = |w: &str| words(&p).contains(w);
    // Another scan that's still held changes nothing. Then the first switch, with the Library on the page.
    hold(1, "private_ready=0, answers_ready=0");
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(5) { slint::platform::update_timers_and_animations(); s.settle() }
    held();
    hold(2, "private_ready=1, answers_ready=0");
    wait(&|| shows("Zebra report"));
    assert_eq!((p.get_trouble().as_str(), shows("The answer to")), ("", false));
    // The second one comes while he has the map up, and is there when he's back.
    switch(&s.ui, false); s.settle();
    hold(3, "private_ready=1, answers_ready=1");
    switch(&s.ui, true);
    wait(&|| shows("The answer to"));
    // And it can all be held back again.
    hold(4, "private_ready=0, answers_ready=1");
    wait(&|| p.get_trouble() != "");
    held();
    // With a report open, a file that can't say what's private clears it: one with no such column, and three damaged ones.
    // A good file after it comes in by itself.
    let open = |n: i64| {
        hold(n, "private_ready=1, answers_ready=1");
        wait(&|| shows("Zebra report") && p.get_trouble().is_empty());
        let i = library().unwrap().borrow().desk.books.at[&2];
        p.invoke_read(i as i32); s.settle();
        assert_eq!((p.get_page(), p.get_book().title.as_str()), (READ, "Zebra report"));
        assert!(shows("About Zebra report"));
    };
    let gone = |what: &str| { assert_eq!((p.get_page(), p.get_columns().row_count()), (SHELVES, 0), "{what}"); s.clean(what); println!("checked: {what} cleared the report") };
    open(5);
    hold(6, "private_ready=1, answers_ready=1"); Db::make(&db, "alter table about drop column private_ready;");
    wait(&|| p.get_trouble().starts_with("What's private in here is still being checked")); gone("a file with no private_ready");
    open(7);
    std::fs::write(&db, "Zebra report, and not a database at all. ".repeat(60)).unwrap();
    wait(&|| p.get_trouble().starts_with("The Library's file is damaged")); gone("a damaged file");
    // Damaged where only the reports are: it opens, and says it's checked, and then can't be read.
    open(8);
    hold(9, "private_ready=1, answers_ready=1");
    let mut at = (0, 0);
    Db::open(&db).unwrap().each("select rootpage, (select page_size from pragma_page_size) from sqlite_master where name='pieces'", &[], |r| at = (r.n(0), r.n(1))).unwrap();
    let mut bytes = std::fs::read(&db).unwrap();
    bytes[(at.0 as usize - 1) * at.1 as usize..][..at.1 as usize].fill(0);
    std::fs::write(&db, bytes).unwrap();
    wait(&|| p.get_trouble().starts_with("The Library's file is damaged")); gone("one damaged in the middle");
    open(10);
    std::fs::write(&db, "").unwrap();
    wait(&|| p.get_trouble().starts_with("The Library's file is damaged")); gone("an empty file");
    // Whatever stops a read, the page clears. The same file, once it can be read again, brings it back with nothing pressed.
    let comes = |yes: &dyn Fn() -> bool| { let t = Instant::now(); while !yes() && t.elapsed() < Duration::from_secs(9) { slint::platform::update_timers_and_animations(); s.settle() } yes() };
    let (away, lock, file) = (db.with_extension("away"), RefCell::new(None), RefCell::new(None));
    let alone = || std::os::windows::fs::OpenOptionsExt::share_mode(std::fs::OpenOptions::new().read(true), 0).open(&db).unwrap();
    let cases: [(&str, &dyn Fn(), &dyn Fn()); 4] = [
        ("a locked file", &|| *lock.borrow_mut() = Some(Db::lock(&db)), &|| *lock.borrow_mut() = None),
        ("a missing file", &|| std::fs::rename(&db, &away).unwrap(), &|| std::fs::rename(&away, &db).unwrap()),
        ("a file that can't be opened", &|| { *file.borrow_mut() = Some(alone()); assert!(db.is_file() && Db::open(&db).is_err()) }, &|| *file.borrow_mut() = None),
        ("an error late in the read", &|| Db::make(&db, "alter table searches rename to not_searches"), &|| Db::make(&db, "alter table not_searches rename to searches")),
    ];
    let mut wrong = vec![];
    for (i, (what, harm, undo)) in cases.iter().enumerate() {
        open(11 + 2 * i as i64);
        hold(12 + 2 * i as i64, "private_ready=1, answers_ready=1");
        harm();
        if comes(&|| p.get_trouble() != "") { gone(what) } else { wrong.push(format!("{what} left the report up")) }
        undo();
        if !comes(&|| shows("Zebra report") && p.get_trouble().is_empty()) { wrong.push(format!("after {what}, the good one didn't come back")) }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The words inside a private piece, or one that only its name shows of, are never found, never read, and never on a page.
fn name_only(dir: &Path) {
    let (db, t) = (dir.join("knowledge.db"), crate::load::now() - 60);
    let d = dir.to_string_lossy().replace('\\', "/");
    let body = |id: i32| match id { 1 => "A walrus and a heron.", 2 | 3 | 5 => "Narwhal: the walrus and a narwhal.", _ => "A heron." };
    let titles = ["", "Plain masts", "Quince guide", "Hidden guide", "Plain ropes", "Medlar guide"];
    // 2 is as the file gives one. 5 still has its path and its answer, which it shouldn't, and 3 is private and has everything.
    let write = |name_only: bool, made: i64| {
        let mut sql = format!("{TABLES} alter table pieces add column why_hidden text; insert into about values({t},{},1,1,1,1,1,0,1);", t + made);
        for id in 1..=5 {
            let n = name_only && (id == 2 || id == 5);
            let path = if n && id == 2 { String::new() } else { format!("{d}/{id}.md") };
            sql += &format!("insert into pieces values({id},'memory','{}','{}','Boats','Harbor','{path}',{t},{},9,0,1,'',{},0,0,'{}');", titles[id as usize], if id == 4 || id == 1 { "Fine." } else { "The narwhal answer." }, t, (id == 3) as i32, if n { "Name only: its text mentions private things" } else { "" });
            sql += &format!("insert into uses values({id},{t},'opened','chat:made-up:a','Chat one',0,'Claude',1); insert into finds values('{id}',{id},'{} find','in use','','');", if id == 4 || id == 1 { "Plain" } else { "Narwhal" });
        }
        sql += &cleared(dir);
        if name_only { sql += "update pieces set sha256='' where id=2;" }
        let part = db.with_extension("part");
        Db::make(&part, &sql);
        std::fs::rename(part, &db).unwrap();
    };
    let mut fts = "create virtual table fts using fts5(title, path, body, tokenize='porter unicode61');".to_owned();
    for id in 1..=5 { std::fs::write(dir.join(format!("{id}.md")), format!("# {}\n\n{}\n", titles[id as usize], body(id))).unwrap(); fts += &format!("insert into fts(rowid, title, path, body) values({id},'{}','{d}/{id}.md','{}');", titles[id as usize], body(id)) }
    Db::make(&dir.join("library.db"), &fts);
    write(false, 0);
    let s = Stand::new(60);
    let p = s.page();
    let at = |id: i64| library().unwrap().borrow().desk.books.at.get(&id).copied().unwrap() as i32;
    let found = |w: &str| { p.invoke_go(SHELVES); s.settle(); p.invoke_search(w.into()); s.settle(); let mut v: Vec<String> = p.get_list().iter().map(|b| b.title.to_string()).collect(); v.sort(); v };
    let none = |w: &str| { let s = words(&p) + &library().unwrap().borrow().note.0; assert!(!s.contains("arwhal"), "{w}: {}", s.lines().filter(|l| l.contains("arwhal")).collect::<Vec<_>>().join("\n")) };

    // Before it's marked, it's found by what's inside and it can be read. The private one never is.
    assert_eq!(found("narwhal"), ["Medlar guide", "Quince guide"]);
    p.invoke_go(SHELVES); s.settle();
    p.invoke_read(at(2)); s.settle();
    assert_eq!(p.get_page(), READ);
    assert!(words(&p).contains("the walrus and a narwhal"));

    // It's marked while he's reading it. The page goes to its place in the list, with its name and nothing from inside.
    library().unwrap().borrow_mut().since = Instant::now().checked_sub(Duration::from_secs(60)).unwrap();
    write(true, 1);
    read();
    s.settle();
    assert_eq!((p.get_page(), p.get_book().title.as_str(), p.get_can_read()), (LIST, "Quince guide", false));
    assert_eq!(p.get_page_trouble(), "This mentions private things, so its text isn't shown here.");
    none("marked while open");

    for (w, titles) in [("narwhal", &[][..]), ("walrus", &["Plain masts"]), ("heron", &["Plain masts", "Plain ropes"]), ("quince", &["Quince guide"]), ("medlar", &["Medlar guide"]), ("hidden", &[]), ("guide narwhal", &[]), ("quince walrus", &[]), ("answer", &[])] {
        assert_eq!(found(w), titles, "{w}");
        // The numbers beside a search say no more than its rows do.
        assert_eq!(p.get_kinds().row_data(ALL).unwrap(), slint::format!("Everything {}", titles.len()), "{w}");
        if !titles.is_empty() { assert_eq!(p.get_found(), slint::format!("{} found", titles.len()), "{w}") }
        if !w.contains("narwhal") { none(w) }
    }

    // Its name, its kind, its subject, and its uses are there, and nothing opens it.
    for (id, name) in [(2, "Quince guide"), (5, "Medlar guide")] {
        p.invoke_go(SHELVES); s.settle();
        p.invoke_read(at(id)); s.settle();
        let b = p.get_book();
        assert_eq!((p.get_page(), b.title.as_str(), b.subject.as_str(), b.opened, b.private, p.get_can_read()), (LIST, name, "Boats", 1, false, false));
        assert_eq!(p.get_page_trouble(), "This mentions private things, so its text isn't shown here.");
        for a in ["read", "open", "folder", "path"] { p.invoke_act(a.into()); s.settle(); assert_eq!((p.get_page(), p.get_note().as_str()), (LIST, "This mentions private things, so its text isn't shown here."), "{a}"); none(a) }
        p.invoke_act("who".into()); s.settle();
        assert_eq!(p.get_who().row_count(), 1);
        for n in [ORDER, FINDS, SHELVES] { p.invoke_go(n); s.settle(); none("another page") }
    }
    // A file that isn't the exact one that was cleared isn't read, from any page, even with the same date and size.
    let one = dir.join("1.md");
    let (was, date) = (std::fs::read(&one).unwrap(), std::fs::metadata(&one).unwrap().modified().unwrap());
    let put = |b: &[u8], later: u64| { std::fs::write(&one, b).unwrap(); std::fs::File::options().write(true).open(&one).unwrap().set_modified(date + Duration::from_secs(later)).unwrap() };
    write(true, 2);
    put(b"# Plain masts\n\nA walrus, a heron, and a narwhal.\n", 1);
    read(); s.settle(); p.invoke_take_fresh(); s.settle();
    p.invoke_go(SHELVES); p.invoke_pick_kind(ALL as i32); s.settle(); none("shelves, changed since");
    assert_eq!(found("heron"), ["Plain ropes"]);
    assert_eq!(found("plain"), ["Plain masts", "Plain ropes"]);
    // Its rows are drawn, so each one's line is looked for.
    for i in 0..2 { let _ = p.get_list().row_data(i); }
    s.settle();
    none("a line in it, changed since");
    p.invoke_read(at(1)); s.settle();
    let says = data::newer(t + 2, crate::load::now());
    assert!(says.starts_with("It's changed since it was last checked, at ") && says.contains(&crate::load::clock(t + 2)));
    assert_eq!((p.get_page(), p.get_can_read(), p.get_page_trouble().as_str(), p.get_note().as_str()), (LIST, false, says.as_str(), says.as_str()));
    none("read, changed since");
    // The cleared one again can be read, whatever its date. One of the same size and date with other words can't.
    put(&was, 900); p.invoke_read(at(1)); s.settle(); assert_eq!((p.get_page(), p.get_can_read()), (READ, true));
    // A link in it opens a report that shows, and nothing else: 2 and 5 are name only, 3 is private, one was never listed, and one isn't there.
    // 6 is there, and the file has no row for it, which is what an unread one looks like.
    std::fs::write(dir.join("6.md"), "# New\n").unwrap();
    std::fs::create_dir_all(dir.join("more")).unwrap();
    let whole = format!("file:///{d}/3.md");
    let refused = |l: &str| {
        p.invoke_link(l.into()); s.settle();
        assert_eq!((p.get_page(), p.get_book().title.as_str(), p.get_note().as_str()), (READ, "Plain masts", ELSEWHERE), "{l}");
    };
    for l in ["2.md", "3.md", "5.md", "6.md", "3.MD", "./3.md#part", "more/../3.md", &whole, &whole[8..], &whole.replace("file:///", "file://localhost/"), "library.db", "more", ".", "..", "nowhere.md", "#part", "http://localhost:3773/", "http://127.0.0.1/"] { refused(l) }
    // The one that shows opens however it's written.
    let opens = |l: &str| {
        p.invoke_link(l.into()); s.settle();
        assert_eq!((p.get_page(), p.get_book().title.as_str()), (READ, "Plain ropes"), "{l}");
        p.invoke_back(); s.settle();
        assert_eq!((p.get_page(), p.get_book().title.as_str()), (READ, "Plain masts"));
    };
    for l in ["4.md", "4.MD#part", "more/../4.md", &format!("file:///{d}/4.md"), &format!("{d}/4.md").to_uppercase()] { opens(l) }
    // It's hidden while this page is open, and the Library hasn't read that yet. It's asked again at the press.
    for (off, on) in [("private=1", "private=0"), ("why_hidden='Name only: its text mentions private things'", "why_hidden=''"), ("gone=1", "gone=0")] {
        Db::make(&db, &format!("update pieces set {off} where id=4;"));
        refused("4.md");
        Db::make(&db, &format!("update pieces set {on} where id=4;"));
        opens("4.md");
    }
    Db::make(&db, "update about set private_ready=0;");
    refused("4.md");
    for a in ["open", "folder", "path"] { p.invoke_act(a.into()); s.settle(); assert_eq!(p.get_note(), "It can't be opened from here right now.", "{a}") }
    Db::make(&db, "update about set private_ready=1;");
    // A folder never opens, by a link or by a button, listed with no hash or with one.
    Db::make(&db, &format!("insert into pieces(id,kind,title,path,private,gone,sha256) values(7,'tool','A box','{d}/more',0,0,''),(8,'tool','A crate','{d}',0,0,'{}'); update about set made=made+1", "a".repeat(64)));
    read(); s.settle(); p.invoke_take_fresh(); s.settle();
    p.invoke_go(SHELVES); s.settle(); p.invoke_read(at(1)); s.settle();
    for l in ["more", "more/", "./more/../more", ".", &format!("{d}/more"), &format!("file:///{d}")] { refused(l) }
    for id in [7, 8] {
        assert!(!data::clear_now(library().unwrap().borrow().desk.piece(at(id) as u32)));
        for a in ["read", "open", "folder", "path"] {
            p.invoke_go(SHELVES); s.settle(); p.invoke_read(at(id)); s.settle(); p.invoke_act(a.into()); s.settle();
            assert_eq!((p.get_page(), p.get_can_read(), p.get_note().as_str()), (LIST, false, "It's a folder, so it doesn't open from here."), "{id} {a}");
        }
    }
    p.invoke_go(SHELVES); s.settle(); p.invoke_read(at(1)); s.settle();
    // Its words changed since somebody read it.
    let ropes = std::fs::read(dir.join("4.md")).unwrap();
    std::fs::write(dir.join("4.md"), "# Plain ropes\n\nA narwhal.\n").unwrap();
    refused("4.md");
    std::fs::write(dir.join("4.md"), ropes).unwrap();
    opens("4.md");
    p.invoke_back(); s.settle();
    let other: Vec<u8> = was.iter().map(|b| if *b == b'w' { b'v' } else { *b }).collect();
    put(&other, 900);
    assert!(!data::as_checked(&one, &library().unwrap().borrow().desk.piece(at(1) as u32).sha));
    // With no hash in the file there's nothing to hold it against, so nothing is read.
    put(&was, 0);
    Db::make(&db, "update pieces set sha256='', path='' where id=1; update pieces set sha256=null where id=4; update about set made=made+1");
    read(); s.settle(); p.invoke_take_fresh(); s.settle();
    assert!(found("heron").is_empty());
    for id in [1, 4] { p.invoke_go(SHELVES); s.settle(); p.invoke_read(at(id)); s.settle(); assert_eq!((p.get_page(), p.get_can_read()), (LIST, false)); assert!(p.get_page_trouble().starts_with("It's changed since")) }
    // One that's gone says so.
    write(true, 4);
    read(); s.settle(); p.invoke_take_fresh(); s.settle();
    std::fs::remove_file(&one).unwrap();
    p.invoke_go(SHELVES); s.settle(); p.invoke_read(at(1)); s.settle();
    assert_eq!((p.get_page(), p.get_note().as_str()), (LIST, "The file isn't there any more."));

    // One that's private says less: not even its name.
    p.invoke_place(ASIDE, 2); s.settle();
    assert_eq!(p.get_list().iter().map(|b| b.title.to_string()).collect::<Vec<_>>(), [format!("A private {}", KINDS[KINDS.iter().position(|k| k.0 == "memory").unwrap()].2)]);
    none("private ones");

    // One whose text just hasn't been read in full keeps its checked answer, and still nothing from inside.
    write(true, 9);
    Db::make(&db, "update pieces set why_hidden='Name only: nobody has read its full text yet', answer='A checked answer.' where id=2; update finds set text='A checked find' where piece=2;");
    read();
    s.settle();
    // This hides nothing more, so it waits for his click.
    p.invoke_take_fresh();
    s.settle();
    assert_eq!(found("checked answer"), ["Quince guide"]);
    p.invoke_go(SHELVES); s.settle();
    p.invoke_read(at(2)); s.settle();
    assert_eq!((p.get_page(), p.get_book().answer.as_str(), p.get_can_read()), (LIST, "A checked answer.", false));
    assert_eq!(p.get_page_trouble(), "Nobody has read all of it yet, so its text isn't shown here.");
    none("a checked answer");
    p.invoke_go(FINDS); s.settle();
    assert!(words(&p).contains("A checked find"));
    // 5 is name only for what's inside it, so its find stays out.
    none("a checked find");
    assert!(found("narwhal").is_empty());
}

fn opening_count(s: &str, counted: bool) -> i64 {
    let n = if counted { s } else { s.strip_prefix("at least ").expect("missing lower bound") };
    n.replace(',', "").parse().unwrap()
}

/// Every line at the side, every kind, every shelf, and every state of a find: what it says, and what a click on it shows.
fn count(dir: &Path) {
    if std::env::var_os("PC_MAP_COUNT").is_none() { crowd(dir) }
    let s = Stand::new(25);
    let p = s.page();
    let (mut wrong, mut looked) = (vec![], 0);
    let mut same = |what: String, says: i64, is: i64| { looked += 1; if says != is { wrong.push(format!("{what}: says {says}, and it's {is}")) } };
    let end = |s: &str| s.rsplit(' ').next().unwrap().parse::<i64>().unwrap();
    let kind = || end(&p.get_kinds().row_data(p.get_kind() as usize).unwrap());
    let rows = || if p.get_page() == USED { kind() } else { p.get_list().row_count() as i64 };
    let here = || library().unwrap().borrow().here.clone();
    let to = |h: &Here| { library().unwrap().borrow_mut().here = h.clone(); with(&|_| {}); s.settle() };
    let chat = library().unwrap().borrow().desk.books.names.iter().filter(|n| n.1.len() > 3 && n.1 != data::HIDDEN).map(|n| n.0.clone()).min().unwrap();
    p.invoke_go(SHELVES); s.settle();
    let words = p.get_columns().row_data(0).unwrap().shelves.row_data(0).unwrap().lead.title.split(' ').find(|w| w.len() > 3).unwrap_or("the").to_owned();
    let place = Here { state: -1, ..Default::default() };
    let on = |page, kind| Here { page, kind, ..place.clone() };
    let mut places = vec![on(SHELVES, None), on(LIST, Some(0)), on(LIST, Some(2)), on(LIST, None), on(USED, None), on(USED, Some(0)), Here { typed: words.clone(), ..on(LIST, None) }, Here { typed: words, ..on(LIST, Some(0)) }, Here { chat: Some(chat), ..on(LIST, None) }];
    places.push(Here { filter: Some((ASIDE, 1)), ..on(LIST, Some(0)) });
    places.push(Here { filter: Some((ASIDE, 2)), ..on(LIST, Some(0)) });
    for h in &places {
        to(h);
        let name = format!("page {} kind {:?} typed {:?} chat {} filter {:?}", h.page, h.kind, h.typed, h.chat.is_some(), h.filter);
        if h.page == LIST { same(format!("{name}, its kind"), kind(), rows()) }
        let lines: Vec<_> = p.get_all_places().iter().filter(|l| (SUBJECT..=MONTH).contains(&l.what) || l.what == ASIDE).collect();
        // The lines of each sort add up to what's listed, before one of them is picked.
        if h.filter.is_none() { for w in [SUBJECT, PROJECT, MONTH] { let v: Vec<_> = lines.iter().filter(|l| l.what == w).collect(); if !v.is_empty() { same(format!("{name}, all of sort {w}"), v.iter().map(|l| l.count as i64).sum(), kind()) } } }
        if h.page <= LIST && h.chat.is_none() && h.filter != Some((ASIDE, 2)) {
            let n: i64 = p.get_hint().split(' ').nth(1).unwrap().replace(',', "").parse().unwrap();
            same(format!("{name}, the search box"), n, end(&p.get_kinds().row_data(h.kind.unwrap_or(ALL)).unwrap()));
        }
        // A real file has hundreds of lines. The first few of each sort and the last one go through the same steps as all.
        for (i, l) in lines.iter().enumerate().filter(|(i, l)| !l.on && (dir.join("knowledge.db").exists() || *i < 6 || lines.get(i + 1).is_none_or(|n| n.what != l.what) || lines[i - 1].what != l.what)) {
            p.invoke_place(l.what, l.id); s.settle();
            same(format!("{name}, line {i} of sort {}", l.what), l.count as i64, rows());
            to(h);
        }
        for k in 0..=ALL {
            let says = end(&p.get_kinds().row_data(k).unwrap());
            p.invoke_pick_kind(k as i32); s.settle();
            if p.get_page() == LIST { same(format!("{name}, kind {k}"), says, rows()) } else { same(format!("{name}, kind {k}"), says, kind()) }
            to(h);
        }
        // Two at once: a line, and then each kind.
        if let Some(l) = lines.iter().find(|l| !l.on && l.count > 1) {
            p.invoke_place(l.what, l.id); s.settle();
            let both = here();
            for k in 0..=ALL { let says = end(&p.get_kinds().row_data(k).unwrap()); p.invoke_pick_kind(k as i32); s.settle(); same(format!("{name}, a line and kind {k}"), says, rows()); to(&both) }
        }
    }
    // The shelves, each way they can be sorted.
    for by in 0..3 {
        let h = Here { by, ..on(SHELVES, None) };
        to(&h);
        let shelves: Vec<_> = p.get_columns().iter().flat_map(|c| c.shelves.iter().collect::<Vec<_>>()).collect();
        same(format!("shelves by {by}, all"), shelves.iter().map(|s| s.count as i64).sum(), kind());
        for (i, l) in shelves.iter().enumerate().take(8) {
            same(format!("shelf {i} by {by} has room for all it shows"), l.more as i64, (l.count as usize > l.rows.row_count() + (l.lead.n >= 0) as usize) as i64);
            p.invoke_place(by + 1, l.id); s.settle();
            same(format!("shelf {i} by {by}"), l.count as i64, rows());
            to(&h);
        }
    }
    // The finds bar, and its links.
    let n: Vec<i32> = p.get_finds_n().iter().collect();
    for st in -1..4 { p.invoke_pick_find_state(st); s.settle(); same(format!("finds {st}"), if st < 0 { n.iter().sum::<i32>() } else { n[st as usize] } as i64, p.get_all_finds().row_count() as i64) }
    // How often it's used: the figures against the lists under them.
    for (k, span) in [(None, 0), (None, 1), (None, 2), (Some(0), 2), (Some(2), 0)] {
        to(&Here { span, ..on(USED, k) });
        let two = |s: &str| { let v: Vec<i64> = s.replace(',', "").split(' ').filter_map(|w| w.parse().ok()).collect(); (v[0], v[1]) };
        let f: Vec<_> = p.get_figures().iter().collect();
        if let Some(f) = f.iter().find(|f| f.name.starts_with("used")) { let (a, b) = two(&f.value); same(format!("used {k:?} {span}"), a, p.get_used().row_count() as i64); if !library().unwrap().borrow().desk.books.pieces.iter().any(|q| q.partial) { same(format!("used {k:?} {span}, out of"), b, kind()) } }
        same(format!("opened {k:?} {span}"), opening_count(&f[0].value, p.get_counted()), p.get_used().iter().map(|b| b.opened as i64).sum());
        same(format!("no use on record {k:?}"), p.get_never_line().split_whitespace().next().unwrap().replace(',', "").parse().unwrap(), p.get_never().row_count() as i64);
    }
    // How it's organized: the reports, and the parts they come in.
    to(&on(ORDER, None));
    // What's new and unread has a sentence of its own after the total and its parts.
    let v: Vec<i64> = p.get_shelved().split(" gone from the disk.").next().unwrap().replace([',', '.'], "").split(' ').filter_map(|w| w.parse().ok()).collect();
    same("reports in all".into(), v[0], v[1..].iter().sum());
    same("reports in all, beside the kinds".into(), v[0], p.get_homes().iter().find(|h| h.kind == 0).unwrap().count.replace(',', "").parse().unwrap());
    to(&on(SHELVES, None));
    assert!(p.get_shelved().ends_with(" 12 new, not read yet.") || std::env::var_os("PC_MAP_COUNT").is_some());
    same("reports on the shelves".into(), v[1], end(&p.get_kinds().row_data(0).unwrap()));
    println!("checked {looked} numbers, {} wrong", wrong.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Pieces of every kind, in every state, in a few subjects, projects, and months, used by a few chats.
fn crowd(dir: &Path) {
    let t = crate::load::now() - 60;
    let mut sql = format!("{TABLES} insert into about values({t},{t},1,1,1,1,1,12,1);");
    for id in 1..=140i64 {
        let kind = KINDS[if id % 2 == 0 { 0 } else { id as usize / 2 % ALL }].0;
        let (private, gone, aside) = ((id % 11 == 0) as i32, (id % 13 == 0) as i32, (id % 7 == 0) as i32);
        // One subject and one project have nothing on the shelves.
        let (subject, project) = if aside == 1 && id % 3 == 0 { ("Attic", "Cellar") } else { (["Boats", "Bread", "", "Bees"][id as usize % 4], ["Harbor", "Crumb", ""][id as usize % 3]) };
        sql += &format!("insert into pieces values({id},'{kind}','Plain thing {id}','An answer.','{subject}','{project}','{}/{id}.md',{},{},9,0,1,'chat:made-up:a',{private},{gone},{aside});", dir.to_string_lossy().replace('\\', "/"), t - id % 5 * 40 * 86_400, t - id % 5 * 40 * 86_400);
        for n in 0..id % 4 { sql += &format!("insert into uses values({id},{},'{}','chat:made-up:{}','Chat {}',0,'Claude',1);", t - n * 3 * 86_400, ["opened", "search result", "loaded at start"][(id + n) as usize % 3], ["a", "b"][n as usize % 2], ["one", "two"][n as usize % 2]) }
        if id % 13 == 0 { sql += &format!("insert into uses values({id},{t},'opened','chat:made-up:a','Chat one',0,'Claude',1);") }
        if id % 3 == 0 { sql += &format!("insert into finds values('{id}',{id},'Find {id}','{}','','');", STATES[id as usize / 3 % 4].0) }
    }
    Db::make(&dir.join("knowledge.db"), &sql);
}

fn hide(dir: &Path) {
    let db = dir.join("knowledge.db");
    for (n, t) in [(1, "Plain masts"), (2, "Zebra report"), (3, "Plain ropes")] { std::fs::write(dir.join(format!("{n}.md")), format!("# {t}\n\nAbout {t}.\n\n## More on {t}\n\nThe end.\n")).unwrap() }
    let mut made = crate::load::now() - 100;
    let mut put = |report, chat| { made += 1; file(&db, dir, made, report, chat) };
    put("shows", "shows");

    let s = Stand::new(100);

    let at = |id: i64| library().unwrap().borrow().desk.books.at.get(&id).copied().unwrap() as i32;
    let here = || { let l = library().unwrap(); let l = l.borrow(); (l.here.page, l.back.len(), l.ahead.len()) };
    // Long enough since he came that what's newer waits to be asked for, unless it hides something.
    let long_ago = || library().unwrap().borrow_mut().since = Instant::now().checked_sub(Duration::from_secs(60)).unwrap();
    let show_all = |put: &mut dyn FnMut(&'static str, &'static str)| {
        put("shows", "shows");
        read();
        s.settle();
        s.page().invoke_take_fresh();
        s.settle();
        while here().1 > 0 { s.page().invoke_back(); s.settle() }
        s.page().invoke_go(SHELVES);
        s.settle();
        assert!(words(&s.page()).contains("Zebra report"));
        long_ago();
    };

    for (report, chat) in [("private", "private"), ("private", "unnamed"), ("gone", "unnamed")] {
        let now = format!("{report}, {chat}");
        show_all(&mut put);
        // Everywhere the two names can be: the figures, the finds, the report itself, and what the chat used.
        for n in [USED, ORDER, FINDS] { s.page().invoke_go(n); s.settle() }
        s.page().invoke_read(at(1)); s.settle();
        assert!(s.page().get_made_in().contains("Zebra chat"));
        s.page().invoke_read(at(2)); s.settle();
        assert!(words(&s.page()).contains("More on Zebra report"));
        s.page().invoke_chat("chat:made-up:hid".into()); s.settle();
        assert_eq!(s.page().get_list_name(), "What “Zebra chat” had in front of it");
        assert_eq!(s.page().get_list().row_count(), 3);
        s.page().invoke_read(at(2)); s.settle();
        s.page().invoke_act("who".into()); s.settle();
        // He's on the chat's page, with the report one step back and one step forward.
        s.page().invoke_back(); s.settle();
        s.page().invoke_back(); s.settle();
        let before = here();
        assert_eq!((before.0, before.2), (LIST, 2));

        put(report, chat);
        read();
        s.settle();
        // It went in without a click, and he's still where he was.
        assert_eq!(here(), before, "{now}");
        s.clean(&format!("{now}: the page he was on"));
        assert_eq!(s.page().get_list_name(), data::HIDDEN);
        assert_eq!(s.page().get_list().row_count(), 0);
        assert_eq!(s.page().get_list_empty(), "The records don't name that chat, so what it used isn't shown.");
        let mut seen = vec![];
        while here().1 > 0 { s.page().invoke_back(); s.settle(); s.clean(&format!("{now}: back, {:?}", here())); seen.push(s.page().get_book().title.to_string()) }
        while here().2 > 0 { s.page().invoke_ahead(); s.settle(); s.clean(&format!("{now}: forward, {:?}", here())); seen.push(s.page().get_book().title.to_string()) }
        assert_eq!(seen.iter().any(|t| t == "A private report"), report == "private", "{seen:?}");
        // Asking for either again gives nothing away.
        s.page().invoke_chat("chat:made-up:hid".into()); s.settle();
        s.clean(&format!("{now}: asked for the chat again"));
        s.page().invoke_go(SHELVES); s.settle();
        s.page().invoke_search("zebr".into()); s.settle();
        assert_eq!(s.page().get_list().row_count(), 0);
        s.page().invoke_search("".into()); s.settle();
        s.clean(&format!("{now}: after a search"));
    }

    // He's reading the report itself when it turns private.
    show_all(&mut put);
    s.page().invoke_read(at(2)); s.settle();
    put("private", "shows");
    read();
    s.settle();
    assert_eq!((s.page().get_page(), s.page().get_book().title.as_str()), (LIST, "A private report"));
    assert!(!words(&s.page()).contains("Zebra report") && !words(&s.page()).contains("Zebra find"));

    // Its file is still being read when it turns private, and what was read comes in last.
    show_all(&mut put);
    s.page().invoke_read(at(2));
    let end = Instant::now() + Duration::from_secs(10);
    while s.jobs.lock().unwrap().is_empty() { assert!(Instant::now() < end); std::thread::sleep(Duration::from_millis(1)) }
    let late = std::mem::take(&mut *s.jobs.lock().unwrap());
    put("private", "private");
    read();
    s.settle();
    for f in late { f() }
    s.clean("read before it was hidden");
    s.settle();
    s.clean("read before it was hidden, after a while");

    // The file alone holds everything back, and lets it out again, while the Library is open.
    show_all(&mut put);
    s.page().invoke_read(at(2)); s.settle();
    let change = |to: &str| { let was = data::stamp(); Db::make(&db, &format!("update about set {to}, made=made+1")); assert_ne!(was, data::stamp()); read(); s.settle() };
    change("private_ready=0");
    assert!(s.page().get_trouble().starts_with("What's private in here is still being checked"));
    s.clean("held");
    s.page().invoke_go(USED); s.settle(); s.page().invoke_back(); s.settle(); s.page().invoke_search("zebra".into()); s.settle();
    assert!(!words(&s.page()).contains("Zebra"));
    s.page().invoke_search("".into()); s.settle();
    change("private_ready=1");
    assert_eq!(s.page().get_trouble(), "");
    s.page().invoke_go(SHELVES); s.settle();
    assert!(words(&s.page()).contains("Zebra report") && words(&s.page()).contains("The answer to") && s.page().get_sorted());
    // So does each part of it that can't be trusted yet.
    change("answers_ready=0, subjects_ready=0");
    s.page().invoke_take_fresh(); s.settle();
    assert!(!words(&s.page()).contains("The answer to") && !s.page().get_sorted());
    change("answers_ready=1, subjects_ready=1");
    s.page().invoke_take_fresh(); s.settle();
    assert!(words(&s.page()).contains("The answer to") && s.page().get_sorted());

    // What only changed waits for him, as before.
    show_all(&mut put);
    s.page().invoke_read(at(1)); s.settle();
    put("shows", "shows");
    read();
    s.settle();
    assert_eq!(s.page().get_fresh(), "There's something newer. Show it");
    assert_eq!(s.page().get_page(), READ);
}

#[test]
fn only_a_click_reads_the_checked_name_only_file() {
    alone("only_a_click_reads_the_checked_name_only_file", |dir| {
        let (db, side, made) = (dir.join("knowledge.db"), dir.join("opens.db"), crate::load::now() - 10);
        let path = dir.join("unlisted-location.md");
        let body = b"# Halyard\n\nA chart of the anchorage.";
        std::fs::write(&path, body).unwrap();
        file(&db, dir, made, "shows", "shows");
        Db::make(&db, "alter table pieces add column why_hidden text;
            update pieces set path='',sha256='',why_hidden='Name only: its text is private' where id=2");
        assert!(!data::read(made).unwrap().pieces.iter().any(|q| q.can_open));
        Db::make(&db, "alter table pieces add column can_open integer default 0; update pieces set can_open=1 where id=2");
        Db::make(&side, &format!("create table about(made integer); insert into about values({made});
            create table opens(id integer primary key,path text,sha256 text);
            insert into opens values(2,'{}','{}')", path.display(), data::sha(&path).unwrap()));
        let s = Stand::new(60);
        let p = s.page();
        let i = library().unwrap().borrow().desk.books.at[&2] as i32;
        assert!(!words(&p).contains("Zebra report"));
        p.invoke_place(SCOPE,5); s.settle();
        assert_eq!(p.get_list().row_count(),1);
        p.invoke_pick(i); s.settle();
        assert!(!words(&p).contains("anchorage") && p.get_can_read());
        p.invoke_press(i); s.settle();
        assert_eq!(p.get_page(), READ);
        assert!(words(&p).contains("anchorage"), "{}", p.get_page_trouble());
        assert!(!words(&p).contains("unlisted-location") && !p.get_has_path());
        switch(&s.ui, false);
        assert!(!words(&p).contains("anchorage"));
        switch(&s.ui, true); s.settle();
        assert!(!words(&p).contains("anchorage"));
        let denied = || data::open_named(2, made).err().unwrap();
        Db::make(&side, "update about set made=made+1"); denied();
        Db::make(&side, "update about set made=made-1");
        for (off, on) in [("about set private_ready=0","about set private_ready=1"),
            ("pieces set can_open=0 where id=2","pieces set can_open=1 where id=2"),
            ("pieces set private=1 where id=2","pieces set private=0 where id=2")] {
            Db::make(&db, &format!("update {off}")); denied(); Db::make(&db, &format!("update {on}"));
        }
        let shut = dir.join("knowledge.closed");
        std::fs::write(&shut, "").unwrap(); denied(); std::fs::remove_file(shut).unwrap();
        std::fs::write(&path, "Other bytes").unwrap();
        assert!(denied().contains("changed since"));
        // Rendering must use the supplied bytes even though the path now contains something else.
        assert!(page::checked(&path, body).unwrap().iter().any(|b| b.plain().contains("anchorage")));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(denied(), data::GONE);
        p.invoke_go(LIST); s.settle();
        p.invoke_press(i); s.settle();
        assert_eq!(p.get_page(), LIST);
        assert_eq!(p.get_note(), data::GONE);
        std::fs::write(&path, body).unwrap();
        let shut = || {
            p.invoke_press(i); s.settle();
            assert_eq!(p.get_page(), LIST);
            assert!(!words(&p).contains("anchorage") && !words(&p).contains("unlisted-location"));
        };
        let lock = Db::lock(&side);
        shut(); drop(lock);
        Db::make(&side, "update about set made=made-1");
        shut();
        std::fs::remove_file(&side).unwrap();
        shut();
        Db::make(&db, "update pieces set gone=1,can_open=0,why_hidden='Gone: the file is no longer there' where id=2;
            delete from uses where piece=2; delete from finds where piece=2");
        read(); s.settle(); p.invoke_take_fresh(); s.settle();
        let gone = library().unwrap().borrow().desk.books.at[&2] as i32;
        let was=p.get_page();
        p.invoke_press(gone); s.settle();
        assert_eq!(p.get_note(), data::GONE);
        assert_eq!(p.get_page(), was);
    });
}

#[test]
fn usage_selection_follows_the_list_and_dates_follow_the_span() {
    alone("usage_selection_follows_the_list_and_dates_follow_the_span", |dir| {
        let db = dir.join("knowledge.db");
        file(&db, dir, crate::load::now() - 120, "shows", "shows");
        Db::make(&db, "update about set uses_ready=0; delete from uses where piece=3;
            update pieces set kind='rule' where id=2; update uses set at=at+500 where piece=2;
            update pieces set title='Plain masts' where id=3");
        let s = Stand::new(60);
        let p = s.page();
        library().unwrap().borrow_mut().size = (1280., 800.);
        p.invoke_go(USED); p.invoke_pick_span(1); p.invoke_pick_used_tab(3); p.invoke_pick_kind(0); s.settle();
        assert_eq!(p.get_picked_id(), 3);
        assert!(!key_down(&s.ui, &SharedString::from(slint::platform::Key::Tab), false, false));
        assert_eq!(p.get_scope(), "Includes off-shelf pieces");
        assert!(p.get_all_places().iter().any(|r| r.name == "Kind, including off shelf"));
        assert_eq!(p.get_never().row_count(), 1);
        assert_eq!(p.get_last_open().title, "Plain masts");
        assert_eq!(p.get_last_open().kind, "report");
        assert_eq!(p.get_figures().row_data(0).unwrap().name, "opened in 7 days");
        assert_eq!(opening_count(&p.get_figures().row_data(0).unwrap().value, p.get_counted()), 2);
        p.invoke_pick_used_tab(0); p.invoke_pick_used_sort(5); s.settle();
        assert_eq!(p.get_picked_id(), 1);
        assert!(p.get_used_name().starts_with("Last opened or run in 7 days"));
        p.invoke_go(SHELVES); p.invoke_search("masts".into()); s.settle();
        assert_eq!(p.get_list().row_count(), 2);
        assert_ne!(p.get_list().row_data(0).unwrap().note, p.get_list().row_data(1).unwrap().note);
    });
}

#[test]
fn one_index_for_a_burst_of_searches() {
    alone("one_index_for_a_burst_of_searches", |dir| {
        let path = dir.join("library.db");
        Db::make(&path, "create virtual table fts using fts5(body); insert into fts(rowid,body) values(1,'lighthouse')");
        std::fs::write(dir.join("1.md"), "lighthouse").unwrap();
        let now = crate::load::now();
        file(&dir.join("knowledge.db"), dir, now, "shows", "shows");
        let b = Arc::new(data::read(now).unwrap());
        let mut index = find::Index::default();
        for q in ["lig", "ligh", "lighth", "lighthouse"] {
            let mut hits = vec![];
            find::find(&mut index, &b, q, |f| if f.done { hits = f.hits });
            assert_eq!(hits, [b.at[&1]]);
        }
        assert_eq!(index.opens, 1);
        let fresh = Arc::new(data::read(now).unwrap());
        find::find(&mut index, &fresh, "lighthouse", |_| {});
        assert_eq!(index.opens, 2);
        drop(index);
        std::fs::rename(path, dir.join("replacement.db")).unwrap();
    })
}

#[test]
fn the_closing_marker_wins_even_with_a_read_pending() {
    alone("the_closing_marker_wins_even_with_a_read_pending", |dir| {
        let db = dir.join("knowledge.db");
        let marker = dir.join("knowledge.closed");
        let now = crate::load::now();
        file(&db, dir, now, "shows", "shows");
        let s = Stand::new(50);
        let l = library().unwrap();
        assert!(words(&s.page()).contains("Zebra report"));
        read();
        assert!(l.borrow().reading);
        std::fs::write(&marker, "").unwrap();
        refresh(&l, &s.ui);
        assert_eq!(s.page().get_trouble(), UNCHECKED);
        s.clean("closed before handing over the pending read");
        file(&db, dir, now + 1, "private", "private");
        std::fs::remove_file(marker).unwrap();
        s.settle();
        s.clean("after reopening");
        assert!(s.page().get_trouble().is_empty());
    });
}

#[test]
fn a_deleted_row_with_the_same_file_size_and_time_closes_the_reader() {
    alone("a_deleted_row_with_the_same_file_size_and_time_closes_the_reader", |dir| {
        let db = dir.join("knowledge.db");
        std::fs::write(dir.join("2.md"), "# Zebra report\n\nAbout Zebra report").unwrap();
        file(&db, dir, crate::load::now(), "shows", "shows");
        let s = Stand::new(60);
        let l = library().unwrap();
        let i = l.borrow().desk.books.at[&2];
        s.page().invoke_read(i as i32); s.settle();
        assert!(words(&s.page()).contains("About Zebra report"));
        let old = db.metadata().unwrap();
        Db::make(&db, "delete from pieces where id=2");
        std::fs::File::options().write(true).open(&db).unwrap().set_modified(old.modified().unwrap()).unwrap();
        assert_eq!(db.metadata().unwrap().len(), old.len());
        refresh(&l, &s.ui); s.settle();
        assert!(!words(&s.page()).contains("About Zebra report"));
    })
}

#[test]
fn a_gone_answer_survives_until_a_copy_turns_private() {
    alone("a_gone_answer_survives_until_a_copy_turns_private", |dir| {
        let db = dir.join("knowledge.db");
        let made = crate::load::now();
        for id in [1,2,3] {
            std::fs::write(dir.join(format!("{id}.md")), if id == 1 { "Other evidence" } else { "Original evidence" }).unwrap();
        }
        file(&db, dir, made, "shows", "shows");
        Db::make(&db, "update pieces set gone=1 where id=2; update pieces set title='Zebra duplicate' where id=3");
        let read = || data::read(made).unwrap();
        let before = read();
        let a = &before.pieces[before.at[&2] as usize];
        assert!(a.gone && a.answer.contains("Zebra report") && a.used().n[OPENED][2] == 2);
        Db::make(&db, "update pieces set private=1 where id=3");
        let after = read();
        assert!(hides(&before, &after).0);
        for id in [2,3] {
            let q = &after.pieces[after.at[&id] as usize];
            assert!(q.private && q.answer.is_empty() && q.path.is_empty() && !q.can_open);
            assert!(!q.title.contains("Zebra") && q.used().total == 2);
        }
        assert!(find::names(&after,&["zebra".into()]).is_empty());
        assert!(after.finds.is_empty());
        let b = &after.pieces[after.at[&1] as usize];
        assert!(!b.private && b.answer.contains("Plain masts"));
    })
}

#[test]
fn browse_sixty() { alone("browse_sixty", |dir| {
    let t = std::env::var("FINISH_DATE").ok().and_then(|n| n.parse::<i64>().ok()).unwrap_or_else(|| crate::load::now() - 60);
    let mut sql = format!("{TABLES} insert into about values({t}-14*86400,{t},1,1,1,1,1,0,1); insert into steps values('indexed',{t},1399,0,''); insert into steps values('scanned',{t},1399,0,'');");
    let titles = ["Keeping uploads alive on a weak connection", "When a search should include archived reports", "Keyboard navigation for nested lists", "What makes a good map at street level?", "Compare embedded databases for an offline notebook", "Normalize the volume of a folder of recordings", "Index rebuild after a power cut", "Export a color palette", "How much detail fits on a compact display?", "A shared vocabulary for document states", "Small changes that reduce background work", "Ports", "Tide tables for the outer harbor", "Choosing a fallback font for charts, tables, and navigation when the same interface has to work on a wall display and a small laptop outside", "harbor_sync_retry_2026-12-28_v03.md"];
    let topics = ["Software design","Networks","Automation","Search and retrieval","Writing and editing","Energy","Accessibility","Audio and video","Color science","Data storage","Maps and navigation","Materials","Printing","Sailing","Typography","Developer tools","Photography","Security","Public transport","Weather","Spatial audio"];
    let projects = ["Harbor","Lookout","Tidepool","Fieldnotes","Tidewright","Lantern Road","Snow Line","Paper Kite","Atlas","Backups","Index","Workbench"];
    sql+="create table pictures(sha256 text primary key);";
    // The mockup's invented illustrations are file inputs only. The real
    // cover worker still checks each report and the image bytes it decodes.
    let art = [0,3,4,5,7,8,12,16];
    for n in art {
        let bytes=if let Some(base)=std::env::var_os("FINISH_ART") {
            std::fs::read(Path::new(&base).join(format!("{n}.png"))).unwrap()
        } else { trend(n as u32) };
        std::fs::write(dir.join(format!("demo{n}.png")),&bytes).unwrap();
        sql+=&format!("insert or ignore into pictures values('{}');",data::digest(&bytes).unwrap());
    }
    for i in 0..1399 {
        let id = i+1;
        let topic = if i == 1398 {20} else if i<15 {[1,3,6,10,9,7,3,8,0,4,2,13,13,14,1][i]} else if i<757 {0} else {1+i%19};
        let subject = topics[topic];
        let pr = if i<15 {[0,4,2,6,4,3,1,5,0,4,1,8,8,2,0][i]} else {i%60};
        let project = if i==16 {String::new()} else {projects.get(pr).map(|s| s.to_string()).unwrap_or_else(|| format!("Project {pr:02}"))};
        let title = titles.get(i).map(|s| s.to_string()).unwrap_or_else(|| {
            let action = ["Review", "Save", "Test", "Compare", "Recover", "Trace", "Explain", "Measure", "Improve", "Export", "Update", "Check", "Restore"];
            let subject = ["search results", "map labels", "session histories", "color contrast", "keyboard focus", "the project picker", "audio levels", "chart legends", "drafts", "offline edits", "caption timing", "nested folders"];
            let context = ["on a small screen", "without a connection", "after an update", "before publishing", "in the reader", "in the archive", "across projects", "on a slow network", "after a restart"];
            format!("{} {} {}", action[i%13], subject[(i/13)%12], context[i/156])
        });
        let kind = KINDS[if i<15 {[0,6,1,0,0,3,2,4,0,5,0,0,0,0,0][i]} else if i%5==0 {1+i%6} else {0}].0;
        let date = t - i as i64 * 3950;
        let path = dir.join(format!("{id}.md"));
        let answer = match i {
            0 => "Save the last confirmed chunk locally so an interrupted upload can resume without starting over.",
            1 => "Show current records first.",
            2 => "The left arrow closes an open group, then moves focus to its parent.",
            6 => "Keep the last complete copy until every page of its replacement has been written.",
            9 => "A missing file, an older copy and a private note each need a different label.",
            10 => "One file change can wake several readers.",
            11 => "North Pier is the only landing open to small boats at low tide.",
            _ => "",
        };
        let picture=if art.contains(&i) {format!("![Made up chart](demo{i}.png)\n\n")} else {String::new()};
        if i<24 { std::fs::write(&path,format!("# {title}\n\n{picture}{answer}\n\n## What worked\n\nKeep the last complete version until the next write succeeds.\n")).unwrap(); }
        sql += &format!("insert into pieces values({id},'{kind}','{title}','{answer}','{subject}','{project}','{path}',{date},{date},300,0,1,'chat:made-up:hid',0,0,0);",path=path.to_string_lossy().replace('\\',"/"));
        if pr<12 && i!=16 && i%7!=4 { sql += &format!("insert into uses values({id},{t},'opened','chat:made-up:hid','Build the inbox',0,'Codex',1);") }
        if i==0 {
            for day in [1,3,3,4,6,7,7,8,8,8,10,11,13] {
                let at=t-day*86400;
                sql+=&format!("insert into uses values(1,{at},'opened','chat:made-up:hid','Build the inbox',0,'Codex',1);");
            }
        }
        if i%28==0 { sql += &format!("insert into finds values('{id}',{id},'Store a local checkpoint after each confirmed chunk.','to decide','Should a retry wait for Wi-Fi or start on any connection?','');") }
    }
    // Chats that opened reports, for Usage. Their names are from uses older than anything counted here.
    let chats = [("Build the inbox","Codex","hid"),("Check transfer recovery","Claude","n1"),("Compare older revisions","Codex","n2"),("Field notes","Claude","n3"),(data::HIDDEN,"Claude","n4"),("Build the desktop version","Claude","n5"),("Review the results","Codex","n6"),("The dashboard","Claude","n7")];
    for (name, tool, id) in &chats[1..] { sql += &format!("insert into uses values(1,{t}-40*86400,'opened','chat:made-up:{id}','{name}',0,'{tool}',1);") }
    // Some are loaded when chats start, and two of those aren't opened.
    for (id, n) in [(1, 12), (4, 9), (12, 7), (5, 5), (13, 2)] { for k in 0..n { sql += &format!("insert into uses values({id},{t}-{k}*7000,'loaded at start','chat:made-up:start{k}','Start {k}',0,'Claude',1);") } }
    let mut opens = vec![];
    for i in (0..900i64).filter(|i| matches!(i, 0 | 3 | 4 | 6..=8) || *i > 14 && i % 5 != 0 && i % 4 != 1) {
        for n in 0..(43 - i / 9).max(1) {
            let (_, tool, id) = chats[((if n == 0 { i } else { i + n * n }) % 8) as usize];
            opens.push((i + 1, t - (i * 13 % 7) * 3700 - n * 27_000 % (13 * 86_400), tool, format!("chat:made-up:{id}")));
        }
    }
    lend(dir, t - 14 * 86_400, &opens.iter().map(|o| (o.0, o.1, o.2, o.3.as_str())).collect::<Vec<_>>());
    sql += "update pieces set copies=2 where id=1; update pieces set words=75+id*17 where id<25;";
    sql += &cleared(dir);
    for id in 1..=24 {
        let sha=data::sha(&dir.join(format!("{id}.md"))).unwrap();
        let pictures = art.contains(&(id-1)) as u32;
        sql+=&format!("update pieces set pictures={pictures},sha256='{sha}' where id={id};");
    }
    Db::make(&dir.join("knowledge.db"), &sql);
    Db::make(&dir.join("library.db"), "create virtual table fts using fts5(title,path,body,tokenize='porter unicode61');
        insert into fts(rowid,title,path,body) values(1,'Keeping uploads alive','','A confirmed upload can resume from a checkpoint')");
    // The map doesn't know Backups, Index, or the numbered ones, so those are gray.
    let s=Stand::beside(35,&projects[1..9]);
    let p=s.page();
    if std::env::var("FINISH_THEME").as_deref() == Ok("light") {
        light_fixture(&s.ui);
        p.set_light(true);
    }
    assert_eq!(p.get_page(),LIST,"Library opens on the list");
    assert_eq!(p.get_list().row_count(),1399);
    assert!(p.get_has_book());
    assert!(p.get_panel());
    assert_eq!(p.get_total(),"1,399");
    assert!(p.get_checked().starts_with("Checked at "));
    p.invoke_move_row(1); s.settle(); assert_eq!(p.get_row(),1);
    p.invoke_move_row(-1); s.settle(); assert_eq!(p.get_row(),0);
    p.invoke_pick_by(1);
    let n=p.get_places().iter().filter(|l|l.what==PROJECT).count();
    assert_eq!(n,6,"fold the remaining projects");
    let groups = || p.get_places().iter().filter(|p|p.what==PROJECT).map(|p|p.name.to_string()).collect::<Vec<_>>();
    p.invoke_place(FOLD,1);
    assert_eq!(groups().len(),61); // unfiled has its own row
    p.invoke_quick_filter(1);
    assert_eq!(groups().len(),12);
    p.invoke_quick_filter(0);
    p.invoke_browse_order(1);
    assert!(groups().windows(2).all(|w|w[0].to_lowercase()<=w[1].to_lowercase()));
    p.invoke_narrow("hArB".into());
    assert_eq!(groups(),["Harbor"]);
    p.invoke_narrow("".into()); p.invoke_browse_order(0);
    p.invoke_pick_by(0); p.invoke_pick_by(1);
    assert_eq!(groups().len(),61,"fold state remembered");
    // A project has the map's color, and gray when the map doesn't have it.
    {
        let tint=|n:&str|p.get_all_places().iter().find(|e|e.what==PROJECT && e.name==n).unwrap().tint;
        let gray=slint::Color::from_rgb_u8(0x87,0x88,0x8d);
        let app=s._app.borrow();
        for n in &projects[..9] {
            let [r,g,b]=crate::look::lch(0.76,0.14,app.tree.nodes.iter().find(|q|q.name==*n).unwrap().hue);
            assert_eq!(tint(n),slint::Color::from_rgb_u8(r,g,b),"{n}");
        }
        for n in ["Backups","Index","Project 40"] {assert_eq!(tint(n),gray,"{n}")}
    }
    p.invoke_pick_by(0);
    p.set_list_y(-53.);
    p.invoke_act("map".into());
    assert!(!s.ui.get_library());
    s.ui.invoke_back(); s.settle();
    assert!(s.ui.get_library());
    assert_eq!(p.get_list_y(),-53.);
    p.set_list_y(0.);
    let select = |w,name:&str| p.get_all_places().iter().find(|e|e.what==w && e.name==name).unwrap().id;
    let harbor = select(PROJECT,"Harbor");
    let tide = select(PROJECT,"Tidewright");
    let network = select(SUBJECT,"Networks");
    p.invoke_place(PROJECT,harbor); p.invoke_place(PROJECT,tide);
    p.invoke_place(SUBJECT,network); p.invoke_place(ACTIVITY,1);
    p.invoke_pick_kind(0); p.invoke_pick_sort(3);
    let rows=p.get_list();
    assert!(rows.row_count()>0);
    assert!(rows.iter().all(|r|r.subject=="Networks" && matches!(r.project.as_str(),"Harbor"|"Tidewright")));
    assert_eq!(p.get_chips().row_count(),5);
    p.invoke_place(PROJECT,harbor);
    assert!(p.get_list().iter().all(|r|r.project=="Tidewright"));
    p.invoke_place(RESET,0); p.invoke_pick_sort(0);
    assert_eq!(p.get_list().row_count(),1399);
    assert_eq!(p.get_chips().row_count(),0);
    s.settle();
    if let Some(dst)=std::env::var_os("LIBRARY_SIX_SHOT") {
        use crate::wgpu;
        let hardware = std::env::var("FINISH_CARD").as_deref() == Ok("1");
        assert_ne!(hardware, std::env::var_os("FILM_SOFT").is_some());
        let size = s.ui.window().size();
        let (w,h)=(size.width,size.height);
        s.ui.window().dispatch_event(slint::platform::WindowEvent::Resized {size:slint::LogicalSize::new(w as f32,h as f32)});
        let target = s._app.borrow().gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Library comparison"), size: wgpu::Extent3d {width:w,height:h,depth_or_array_layers:1}, mip_level_count:1,sample_count:1,dimension:wgpu::TextureDimension::D2,
            format:wgpu::TextureFormat::Rgba8Unorm,usage:wgpu::TextureUsages::RENDER_ATTACHMENT|wgpu::TextureUsages::COPY_SRC,view_formats:&[],
        });
        let draw=|| {s.settle(); slint::platform::update_timers_and_animations(); s.win.draw(&target,(w,h));};
        for _ in 0..3 {draw()}
        let dst=Path::new(&dst);
        s._app.borrow().gpu.save(&target, dst);
        assert!(!p.get_pictures());
        let visible=p.get_covers().row_data(0).unwrap().size().width>0;
        if !visible {
            let lib=library().unwrap();
            let l=lib.borrow();
            let q=l.desk.piece(0);
            println!("checked: missing image, count {}, checked {}, source matches {}, paths {}, approved {}", q.pictures,q.sha.len(),l.stamp==data::stamp(),covers::first(q,Instant::now()+Duration::from_secs(2)).is_some(),l.desk.books.pictures.len());
        }
        let thumb = p.get_thumbnails().row_data(0).unwrap().size();
        assert_eq!((thumb.width,thumb.height),(42,20));
        let before=working_set();
        let start=Instant::now();
        p.invoke_view(true);
        let change=start.elapsed();
        slint::platform::update_timers_and_animations();
        s.win.draw(&target,(w,h));
        let frame=start.elapsed();
        for _ in 0..3 {draw()}
        let cols=p.get_grid_across();
        let rows=p.get_page_capacity()/cols;
        println!("checked grid: {w}x{h} {cols} columns {rows} rows");
        let pic=dst.with_file_name(format!("pictures-{w}x{h}.png"));
        s._app.borrow().gpu.save(&target,&pic);
        let after=working_set();
        println!("checked: {w}x{h}, 1399 records, view change {change:?}, through first draw {frame:?}, working set {before} to {after} bytes");
        assert!(p.get_pictures() && covers::preference());
        p.invoke_view(false); assert!(!covers::preference());
        {
            p.invoke_place(FOLD,1);
            for _ in 0..2 {draw()}
            s._app.borrow().gpu.save(&target,&dst.with_file_name(format!("subjects-{w}x{h}.png")));
            p.invoke_place(FOLD,1);
        }
        if hardware {
            assert_eq!((w,h),(1280,640));
            assert!(visible);
            return
        }
        let capture=|name:&str| {
            for _ in 0..2 {draw()}
            s._app.borrow().gpu.save(&target,&dst.with_file_name(format!("{name}-{w}x{h}.png")));
        };
        let (start, was) = (Instant::now(), p.get_list().row_count());
        p.invoke_place(GO,USED);
        println!("checked: Usage of reports made in {:?} from {} opens, after a list of {was}", start.elapsed(), opens.len());
        s.settle();
        assert!(p.get_reports() && p.get_list().row_count() > 300);
        capture("opened");
        p.set_period_open(true); capture("opened-period"); p.set_period_open(false);
        p.invoke_pick_open_tab(2); capture("not-opened");
        p.invoke_pick_open_tab(1); capture("at-start");
        assert_eq!(p.get_list().iter().map(|r| r.opens.to_string()).collect::<Vec<_>>(), ["12 of 12", "9 of 12", "7 of 12", "5 of 12", "2 of 12"]);
        p.invoke_pick_open_tab(3); s.settle();
        assert_eq!(p.get_list().iter().map(|r| r.n).collect::<Vec<_>>(), [11, 12]);
        p.invoke_place(GO,LIST); s.settle(); draw();
        if w > 1280 {
            assert!(visible);
            p.invoke_search("harbor".into()); s.settle(); capture("search");
            p.invoke_place(GO,LIST); s.settle();
            p.invoke_go(USED); p.invoke_pick_span(2); capture("usage");
            return
        }
        p.invoke_place(PROJECT,harbor); p.invoke_place(SUBJECT,network); p.invoke_place(ACTIVITY,1);
        capture("combined");
        p.set_filters_open(true); capture("filters"); p.set_filters_open(false);
        p.invoke_place(RESET,0);
        p.invoke_search("harbor".into()); s.settle(); capture("search");
        p.invoke_search("zzzzmissingrecord".into()); s.settle(); capture("empty");
        p.invoke_place(GO,LIST); s.settle();
        p.invoke_read(p.get_list().row_data(0).unwrap().n);
        capture("read");
        if w <= 1280 {
            p.set_reader_panel(1); capture("contents");
            p.set_reader_panel(2); capture("file");
            p.set_reader_panel(0);
        }
        p.invoke_back(); s.settle();
        assert_eq!(p.get_page(),LIST);
        assert!(visible,"approved picture must reach List");
        p.invoke_go(USED); p.invoke_pick_span(2); capture("usage");
        p.invoke_search("zzzzmissingrecord".into()); s.settle(); capture("empty-usage");
        assert!(!p.get_has_book());
        p.invoke_place(GO,LIST);
        if w < 900 { draw(); draw(); p.set_drawer(true); capture("drawer"); p.set_drawer(false); }
        p.invoke_place(GO,FINDS); capture("decisions");
        p.invoke_go(ORDER); capture("index");
        p.invoke_place(GO,LIST); draw(); draw();
        use slint::platform::{PointerEventButton, WindowEvent as W};
        let click=|x:f32,y:f32| {
            let position=slint::LogicalPosition::new(x,y);
            let button=PointerEventButton::Left;
            for e in [W::PointerMoved{position},W::PointerPressed{position,button},W::PointerReleased{position,button}] {
                s.ui.window().dispatch_event(e);
            }
            draw();
        };
        if w == 1280 && h == 640 {
            click(1250.,24.); assert!(!p.get_panel());
            click(1250.,24.); assert!(p.get_panel());
            click(1180.,24.); assert!(p.get_keys_open());
            click(400.,240.); assert!(!p.get_keys_open());
            click(302.,24.); assert!(p.get_folded());
            click(29.,24.); assert!(!p.get_folded());
            click(55.,135.); assert_eq!(p.get_page(),FINDS);
            click(55.,168.); assert_eq!(p.get_page(),USED);
            click(55.,202.); assert_eq!(p.get_used_tab(),2);
            click(55.,168.); assert_eq!(p.get_used_tab(),0);
            click(55.,235.); assert_eq!(p.get_page(),RESEARCH);
    click(55.,610.); assert_eq!(p.get_page(),ORDER);
            click(55.,65.); assert_eq!(p.get_page(),LIST);
            click(380.,218.); assert_eq!(p.get_row(),1);
            click(380.,218.); assert_eq!(p.get_page(),READ);
            click(315.,30.); assert_eq!(p.get_page(),LIST);
            assert_eq!(p.get_row(),1);
        } else if w == 800 {
            click(30.,28.); assert!(p.get_drawer()); draw();
            click(65.,135.); assert_eq!(p.get_page(),FINDS);
            assert!(!p.get_drawer());
        }
    }
}) }

#[test]
fn map_and_library_round_trip() { alone("map_and_library_round_trip", |dir| {
    for n in 1..=3 {std::fs::write(dir.join(format!("{n}.md")),format!("# Sailing {n}\n\nMade up.")).unwrap()}
    file(&dir.join("knowledge.db"),dir,crate::load::now()-100,"shows","shows");
    let stand=Stand::new(60);
    let p=stand.page();
    let app=&stand._app;
    let chat=app.borrow().tree.find(key("chat:made-up:hid")).unwrap();
    let project=app.borrow().tree.find(key("Harbor")).unwrap();
    let item=library().unwrap().borrow().desk.books.at[&1];
    p.invoke_pick(item as i32);
    stand.settle();
    let before=app.borrow().place();
    p.invoke_act("map".into());
    assert!(!stand.ui.get_library());
    assert_eq!(app.borrow().picked,Some(chat));
    stand.ui.invoke_back();
    stand.settle();
    assert!(stand.ui.get_library());
    assert_eq!(p.get_picked(),item as i32);
    assert_eq!(app.borrow().place().cam.zoom(),before.cam.zoom());
    let visit=|i,a| {
        switch(&stand.ui,false);
        app.borrow_mut().act(a,i);
        let ask=app.borrow_mut().to_library.take().expect("a real match");
        open(Some(ask));
        stand.settle();
        assert!(stand.ui.get_library());
        assert!(p.get_list().row_count()>0);
        p.invoke_back(); stand.settle();
        assert!(!stand.ui.get_library());
    };
    visit(project,Act::Library);
    visit(chat,Act::Reads);
    let mut node=app.borrow().tree.nodes[project as usize].clone();
    node.name="Har-bor".into(); assert!(knows(&node).is_none());
    for kind in [What::Page, What::File] {
        node.what=kind; node.path=Some(dir.join("1.md").to_string_lossy().to_string().into());
        let ask=knows(&node).unwrap();
        open(Some(ask)); stand.settle();
        assert_eq!((p.get_page(),p.get_picked()),(READ,item as i32));
        p.invoke_back(); stand.settle(); assert!(!stand.ui.get_library());
        node.gone=true; assert!(knows(&node).is_none()); node.gone=false;
        node.path=Some("".into()); assert!(knows(&node).is_none());
    }
    open(Some(Ask::Project("Removed".into())));
    assert!(!stand.ui.get_library());
    assert_eq!(app.borrow().steer.said.as_ref().unwrap().0,NO_MATCH);
    app.borrow_mut().tree.nodes[chat as usize].hidden=true;
    app.borrow_mut().act(Act::Reads,chat);
    assert!(app.borrow().to_library.is_none());
    assert_eq!(library().unwrap().borrow().spot(item),Some(project));
    app.borrow_mut().tree.nodes[project as usize].hidden=true;
    assert!(library().unwrap().borrow().spot(item).is_none());
}) }

/// Made-up trend line, drawn locally for the headless Library check.
fn trend(index:u32)->Vec<u8> {
    let (w,h)=(620u32,295u32);
    let mut buf=vec![];
    let mut encoder=png::Encoder::new(&mut buf,w,h);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let points=[(47,235),(75,211),(140,191),(164,147),(228,128),(260,113),(338,115),(366,112),(409,91),(455,80),(474,50),(526,45),(560,22),(600,22)];
    let mut data=vec![];
    for y in 0..h {for x in 0..w {
        let mut rgb=[18u8,31,47];
        if x>=45 && x<=601 && y>=22 && y<=253 {
            if y%50==3 {rgb=[39,56,74]}
            let segment=points.windows(2).find(|pair|pair[0].0<=x && x<=pair[1].0);
            if let Some(&[(a,b),(c,d)])=segment {
                let line=b as i32 + (d as i32-b as i32)*(x-a) as i32/(c-a) as i32;
                let diff=y as i32-line;
                let right=x>360;
                if diff>0 && !(261..360).contains(&x) { rgb=if right {[25,55,65]}else{[29,54,83]} }
                if diff.abs()<3 && (!(261..360).contains(&x) || x%12<6) {rgb=if right {[98,222,185]}else{[96,179,255]}}
                if (x==260 || x==360) && y>113 && y%9<5 {rgb=[169,190,210]}
            }
        }
        if index%3==1 {rgb.swap(0,1)} else if index%3==2 {rgb.swap(1,2)}
        data.extend(rgb);
    }}
    encoder.write_header().unwrap().write_image_data(&data).unwrap();
    buf
}

fn working_set()->usize {
    use windows::Win32::System::{ProcessStatus::{GetProcessMemoryInfo,PROCESS_MEMORY_COUNTERS},Threading::GetCurrentProcess};
    let mut counters=PROCESS_MEMORY_COUNTERS::default();
    // SAFETY: the output struct is the size passed, and this is the test process only.
    unsafe {GetProcessMemoryInfo(GetCurrentProcess(),&mut counters,std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32).unwrap()}
    counters.WorkingSetSize
}

#[test]
fn covers_refuse_unknown_and_changed_bytes() { alone("covers_refuse_unknown_and_changed_bytes", |dir| {
    crate::pictures::begin();
    let report=dir.join("safe.md");
    let pic=dir.join("view.png");
    let bytes=trend(0);
    std::fs::write(&pic,&bytes).unwrap();
    std::fs::write(&report,"# Demo\n\n![Trend](view.png)").unwrap();
    let mut q=data::Piece {path:report.to_string_lossy().into(), pictures:1, words:1,sha:data::sha(&report).unwrap(),..Default::default()};
    let end=||Instant::now()+Duration::from_secs(3);
    let got=||covers::approved(&pic,(310,150),end());
    assert!(got().is_none());
    data::looked_at([data::digest(&bytes).unwrap()].into());
    assert_eq!(covers::first(&q,end()),Some(pic.clone()));
    assert_eq!(got().unwrap().1,310);
    assert!(covers::approved(&pic,(310,150),Instant::now()).is_none());
    for url in ["https://invalid.test/image.png","data:image/png;base64,YQ==","//server/view.png",r"\\server\share\view.png","%5C%5Cserver%5Cview.png"] {
        assert!(page::first_image(&report,format!("![image]({url})").as_bytes()).is_none());
    }
    assert!(page::first_image(&report,b"~~~\n![not a picture](view.png)\n~~~").is_none());
    q.private=true; assert!(covers::first(&q,end()).is_none()); q.private=false;
    q.gone=true; assert!(covers::first(&q,end()).is_none()); q.gone=false;
    q.aside=true; assert!(covers::first(&q,end()).is_none()); q.aside=false;
    q.pictures=0; assert!(covers::first(&q,end()).is_none()); q.pictures=1;
    std::fs::write(&report,"# Changed\n\n![Trend](view.png)").unwrap();
    assert!(covers::first(&q,end()).is_none());
    std::fs::write(&pic,trend(1)).unwrap(); assert!(got().is_none());
    std::fs::write(&pic,bytes).unwrap(); data::looked_at(Default::default()); assert!(got().is_none());
    assert!(!covers::allowed(12000,12000));
    assert!(!covers::allowed(0,1));
    assert!(covers::allowed(620,295));
    assert!(covers::bytes(&pic,8,end()).is_none());
}) }

// The six regressions from the feature-page trial. Rendered geometry is also
// checked on the off-screen window in browse_sixty.
#[test]
fn finish_private_clears_kind() { alone("finish_private_clears_kind", |dir| {
    file(&dir.join("knowledge.db"), dir, crate::load::now(), "private", "shows");
    let s = Stand::new(50);
    let p = s.page();
    for what in [SCOPE, ASIDE] {
        p.invoke_go(LIST);
        p.invoke_pick_kind(1);
        p.invoke_place(what, if what == SCOPE { 4 } else { 2 });
        s.settle();
        assert_eq!(p.get_kind(), ALL as i32);
        assert_eq!(p.get_list().row_count(), 1);
        assert!(p.get_list().row_data(0).unwrap().private);
    }
}) }

#[test]
fn finish_empty_usage_clears_details() { alone("finish_empty_usage_clears_details", |dir| {
    file(&dir.join("knowledge.db"), dir, crate::load::now(), "shows", "shows");
    let s = Stand::new(50);
    let p = s.page();
    p.invoke_act("who".into());
    s.settle();
    assert_eq!(p.get_page(), USED);
    assert!(p.get_has_book());
    p.invoke_search("qqqmissingzzz".into());
    s.settle();
    assert_eq!(p.get_used().row_count(), 0);
    assert!(!p.get_has_book());
    assert!(p.get_book().title.is_empty());
    assert_eq!(p.get_who().row_count() + p.get_days().row_count(), 0);
    assert!(p.get_last_open().title.is_empty());
}) }

#[test]
fn finish_same_usage_population() { alone("finish_same_usage_population", |dir| {
    let t = crate::load::now() - 5;
    let mut sql = format!("{TABLES} insert into about values({t},{t},1,1,1,1,1,0,1);");
    for id in 1..=78 {
        sql += &format!("insert into pieces values({id},'research','Page {id}','','Boats','Harbor','',{t},{t},9,0,1,'',{},{},{});", (id>74) as i32, 0, (id>58 && id<=74) as i32);
        if id <= 33 { sql += &format!("insert into uses values({id},{t},'opened','chat:made-up:a','Boat',0,'Claude',1);") }
    }
    Db::make(&dir.join("knowledge.db"), &sql);
    let s = Stand::new(50);
    let p = s.page();
    p.invoke_go(USED);
    p.invoke_pick_span(2);
    s.settle();
    assert_eq!(p.get_figures().row_data(1).unwrap().value, "33 of 74");
    assert!(p.get_never_line().starts_with("41 of 74"));
    assert_eq!(p.get_used().row_count() + p.get_never().row_count(), 74);
}) }

const SCREEN: &str = include_str!("../../ui/library.slint");

#[test]
fn finish_legend_fits() {
    let legend = SCREEN.split("component WhoUsed").nth(1).unwrap().split("component Used inherits").next().unwrap();
    assert!(legend.contains("[\"Open or run\", \"Search\", \"Hook\", \"Start\"]"));
    assert!(legend.contains("text: Books.book.note; wrap: word-wrap"));
}

#[test]
fn finish_narrow_navigation() {
    let library = SCREEN.split("export component Library").nth(1).unwrap();
    assert!(library.contains("root.drawer") && library.contains("root.drawer = true"));
    assert!(library.contains("Books.go(5)") || library.contains("Books.place-beside"));
}

#[test]
fn finish_sidebar_scrollbar() {
    let rail = SCREEN.split("rail-box := Rectangle").nth(1).unwrap().split("status := Rectangle").next().unwrap();
    assert!(rail.contains("Bar {") && rail.contains("at <=> f.content-y"));
}

// On the unjoined branch the map does not yet expose its light palette.
// The test supplies the same shared Look colors to the off-screen window.
fn light_fixture(ui: &Main) {
    let look = ui.global::<crate::Look>();
    let solid = |v: u32| slint::Color::from_argb_encoded(0xff000000 | v);
    look.set_bg(solid(0xffffff));
    look.set_paper(solid(0xf8f8f9));
    look.set_chosen(solid(0xe4eeff));
    look.set_text(solid(0x18181b));
    look.set_soft(solid(0x60606b));
    look.set_faint(solid(0x686873));
    look.set_wait(solid(0x9b5200));
    look.set_bad(solid(0xc42b2e));
    look.set_good(solid(0x007351));
    look.set_work(solid(0x1965c7));
    look.set_primary(solid(0x1965c7));
    look.set_line(solid(0xdedee0));
    look.set_input_line(solid(0xc7c7cc));
    look.set_hover(solid(0xf0f0f2));
}

#[test]
fn body_only_typo_checks_the_source() { alone("body_only_typo_checks_the_source", |dir| {
    let path = dir.join("library.db");
    Db::make(&path, "create virtual table fts using fts5(title,path,body,tokenize='porter unicode61');
        insert into fts(rowid,body) values(1,'Replace the collar on the mast'),(2,'Look for the column'),(3,'Try the copper sail')");
    let t = crate::load::now();
    std::fs::write(dir.join("1.md"), "Replace the collar on the mast").unwrap();
    std::fs::write(dir.join("2.md"), "Look for the column").unwrap();
    std::fs::write(dir.join("3.md"), "Try the copper sail").unwrap();
    file(&dir.join("knowledge.db"), dir, t, "private", "shows");
    std::fs::write(dir.join("3.md"), "Replaced").unwrap();
    let books = Arc::new(data::read(t).unwrap());
    let mut index = find::Index::default();
    let start = Instant::now();
    for q in ["colar","columx","coper"] {
        let mut result = find::Found::default();
        find::find(&mut index, &books, q, |f| if f.done { result = f });
        if q == "colar" {
            assert_eq!(result.hits,[books.at[&1]]);
            assert_eq!(result.fixed.unwrap().1, "collar");
        } else {
            assert!(result.hits.is_empty() && result.fixed.is_none());
        }
    }
    println!("checked body typo and two withheld candidates in {:?}", start.elapsed());
    assert_eq!(index.opens, 1);
}) }

#[test]
fn private_groups_count_private_items_and_keep_the_scope() { alone("private_groups_count_private_items_and_keep_the_scope", |dir| {
    let db = dir.join("knowledge.db");
    file(&db, dir, crate::load::now(), "private", "shows");
    Db::make(&db,"update pieces set subject='Weather' where id<>2");
    let s = Stand::new(50);
    let p = s.page();
    p.invoke_go(SHELVES);
    p.invoke_place(ASIDE,2);
    s.settle();
    let groups: Vec<_> = p.get_places().iter().filter(|r| r.what == SUBJECT).collect();
    assert_eq!(groups.iter().map(|r| r.count).sum::<i32>(), 1);
    p.invoke_place(SUBJECT,groups[0].id);
    s.settle();
    assert_eq!(p.get_list().row_count(),1);
    assert!(p.get_list().row_data(0).unwrap().private);
}) }

#[test]
fn findings_keep_the_page_when_filtering_by_kind() { alone("findings_keep_the_page_when_filtering_by_kind", |dir| {
    let db=dir.join("knowledge.db");
    file(&db,dir,crate::load::now(),"shows","shows");
    Db::make(&db,"update pieces set kind='rule' where id=2");
    let s=Stand::new(50);
    let p=s.page();
    p.invoke_place(GO,FINDS);
    p.invoke_pick_kind(1);
    s.settle();
    assert_eq!((p.get_page(),p.get_all_finds().row_count()),(FINDS,1));
    p.invoke_pick_kind(0);
    s.settle();
    assert_eq!((p.get_page(),p.get_all_finds().row_count()),(FINDS,0));
    p.invoke_go(RESEARCH + 1);
    s.settle();
    assert_eq!(p.get_page(),FINDS);
    assert!(p.get_note_bad());
}) }

#[test]
fn list_reader_and_map_keep_the_row_and_scroll() { alone("list_reader_and_map_keep_the_row_and_scroll", |dir| {
    use slint::platform::{Key,WindowEvent as W};
    crowd(dir);
    let db=dir.join("knowledge.db");
    std::fs::write(dir.join("focus.md"),"# Heading\n\nRead this.\n\n## Body\n\nDone.").unwrap();
    let hash=data::sha(&dir.join("focus.md")).unwrap();
    let path=dir.join("focus.md").to_string_lossy().replace('\\',"/");
    Db::make(&db,&format!("alter table pieces add column sha256 text; update pieces set path='{path}',sha256='{hash}',project='Harbor',made_in='chat:made-up:hid' where private=0 and gone=0"));
    let s=Stand::new(50);
    let p=s.page();
    let press=|k:SharedString| {
        for e in [W::KeyPressed{text:k.clone()},W::KeyReleased{text:k}] { s.ui.window().dispatch_event(e) }
        s.settle(); slint::platform::update_timers_and_animations();
    };
    for (k,i) in [("2",1),("3",2),("1",0)] { press(k.into()); assert_eq!(p.get_detail(),i); }
    for key in ["f","t","a","?"] {
        press(key.into());
        assert!(match key { "f"=>p.get_filters_open(),"t"=>p.get_sorting_open(),"a"=>p.get_actions_open(),_=>p.get_keys_open() });
        press(Key::Escape.into());
        assert!(!p.get_filters_open() && !p.get_sorting_open() && !p.get_actions_open() && !p.get_keys_open());
    }
    press("v".into());
    assert!(p.get_pictures());
    press(Key::DownArrow.into()); assert_eq!(p.get_row(),p.get_grid_across());
    press(Key::RightArrow.into()); assert_eq!(p.get_row(),p.get_grid_across()+1);
    press("v".into());
    let row=(24..50).find(|i| !p.get_list().row_data(*i).unwrap().gone).unwrap();
    p.invoke_move_row(row as i32-p.get_row()); s.settle();
    p.set_list_y(-1100.);
    let was=(p.get_picked_id(),p.get_row(),p.get_list_y());
    press(Key::Return.into()); assert_eq!(p.get_page(),READ);
    press("b".into()); assert_eq!(p.get_reader_panel(),1);
    press("d".into()); assert_eq!(p.get_reader_panel(),2);
    press(Key::Escape.into()); assert_eq!(p.get_page(),LIST);
    assert_eq!((p.get_picked_id(),p.get_row(),p.get_list_y()),was);
    press("m".into()); assert!(!s.ui.get_library());
    s.ui.invoke_back(); s.settle();
    assert!(s.ui.get_library());
    assert_eq!((p.get_picked_id(),p.get_row(),p.get_list_y()),was);
}) }

#[test]
fn every_library_action_uses_the_invented_home() { alone("every_library_action_uses_the_invented_home", |dir| {
    for id in 1..=3 { std::fs::write(dir.join(format!("{id}.md")), format!("# Entry {id}\n\n## Notes\n\nOnly made-up data.")).unwrap() }
    file(&dir.join("knowledge.db"), dir, crate::load::now()-10, "shows", "shows");
    let s = Stand::new(45);
    let p = s.page();
    assert!(ONLY_LOOK.load(Relaxed));
    assert_eq!(p.get_picked_id(),1);
    // No operating system actions or clipboard calls are allowed in this stand.
    for (key,name,expected) in [("o","open","Open "),("s","folder","Show "),("p","path","CopyPath "),("c","chat","Open chat:")] {
        for keyboard in [false,true] {
            if keyboard { assert!(key_down(&s.ui,key,false,false)); } else { p.invoke_act(name.into()); }
            s.settle();
            assert!(p.get_note().starts_with(&format!("Would do: {expected}")), "{name} {keyboard}: {}",p.get_note());
        }
    }
    let subject = p.get_places().iter().find(|r| r.what == SUBJECT).unwrap();
    p.invoke_place_beside(subject.what,subject.id,390.,350.,570.,30.,260.);
    assert_eq!(p.get_chips().row_count(),1);
    p.invoke_place(RESET,0);
    p.invoke_ask_again("masts".into()); s.settle();
    assert_eq!(p.get_list().row_count(),1);
    p.invoke_clear(); s.settle(); assert_eq!(p.get_list().row_count(),3);
    for by in 0..3 { p.invoke_pick_by(by); assert_eq!(p.get_by(),by); }
    for n in 0..4 { p.invoke_browse_order(n); assert_eq!(p.get_side_order(),n); }
    for q in 0..5 { p.invoke_quick_filter(q); assert_eq!(p.get_quick(),q); }
    p.invoke_quick_filter(0);
    for n in 0..5 { p.invoke_pick_sort(n); assert_eq!(p.get_sort(),n); }
    for (what,last) in [(ACTIVITY,6),(SCOPE,5)] {
        for id in 1..=last {
            p.invoke_place(what,id);
            assert!(p.get_chips().iter().any(|r|r.what == what && r.id == id));
            p.invoke_place(RESET,0);
        }
    }
    p.invoke_place(GO,LIST); s.settle();
    p.invoke_read(p.get_picked()); s.settle();
    assert_eq!(p.get_page(),READ);
    p.invoke_scrolled(1);
    p.invoke_back(); s.settle();
    p.invoke_ahead(); s.settle(); assert_eq!(p.get_page(),READ);
    p.invoke_back(); s.settle();
    p.invoke_place(GO,USED);
    for span in 0..3 {
        p.invoke_pick_span(span); assert_eq!(p.get_span(),span);
        for n in 0..6 { p.invoke_pick_used_sort(n); assert_eq!(p.get_used_sort(),n); }
        for n in 0..4 { p.invoke_pick_used_tab(n); assert_eq!(p.get_used_tab(),n); }
    }
    p.invoke_place(GO,FINDS);
    for n in -1..4 { p.invoke_pick_find_state(n); assert_eq!(p.get_find_state(),n); }
    p.invoke_to_map(); assert!(!s.ui.get_library());
    assert!(key_down(&s.ui,"2",true,false)); assert!(s.ui.get_library());
}) }

#[test]
fn first_click_reaches_each_toolbar_after_resizing() { alone("first_click_reaches_each_toolbar_after_resizing", |dir| {
    use slint::platform::{PointerEventButton,WindowEvent as W};
    file(&dir.join("knowledge.db"),dir,crate::load::now()-30,"shows","shows");
    let s=Stand::new(30);
    let p=s.page();
    let flush=|| { slint::platform::update_timers_and_animations(); s.settle(); slint::platform::update_timers_and_animations(); };
    let resize=|w,h| {
        s.ui.window().dispatch_event(W::Resized{size:slint::LogicalSize::new(w,h)});
        flush();
    };
    let click=|x,y| {
        let position=slint::LogicalPosition::new(x,y);
        let button=PointerEventButton::Left;
        for event in [W::PointerMoved{position},W::PointerPressed{position,button},W::PointerReleased{position,button}] {
            s.ui.window().dispatch_event(event);
        }
        flush();
    };
    resize(1280.,640.);
    click(1250.,24.); assert!(!p.get_panel(),"close details on first click");
    click(1250.,24.); assert!(p.get_panel());
    click(1180.,24.); assert!(p.get_keys_open());
    click(400.,240.); assert!(!p.get_keys_open());
    click(302.,24.); assert!(p.get_folded());
    click(29.,24.); assert!(!p.get_folded());
    click(55.,135.); assert_eq!(p.get_page(),FINDS);
    click(55.,168.); assert_eq!(p.get_page(),USED);
    click(55.,202.); assert_eq!(p.get_used_tab(),2);
    click(55.,168.); assert_eq!(p.get_used_tab(),0);
    click(55.,235.); assert_eq!(p.get_page(),RESEARCH);
    click(55.,610.); assert_eq!(p.get_page(),ORDER);
    click(55.,65.); assert_eq!(p.get_page(),LIST);
    resize(800.,600.);
    click(30.,28.); assert!(p.get_drawer());
    click(65.,135.); assert_eq!(p.get_page(),FINDS);
    assert!(!p.get_drawer());
}) }

#[test]
fn activation_stays_on_the_visible_library_button() { alone("activation_stays_on_the_visible_library_button", |dir| {
    use slint::platform::{Key,WindowEvent as W};
    file(&dir.join("knowledge.db"),dir,crate::load::now()-30,"shows","shows");
    let s=Stand::new(30);
    let p=s.page();
    let send=|event| { s.ui.window().dispatch_event(event); slint::platform::update_timers_and_animations(); };
    send(W::Resized{size:slint::LogicalSize::new(1280.,640.)});
    s.ui.invoke_focus_map();
    let press=|text:SharedString| {
        send(W::KeyPressed{text:text.clone()}); send(W::KeyReleased{text});
        s.settle();
    };
    // Tab must skip the map's covered tabs. Both keys belong to the
    // first visible button, even if the map can also open this report.
    assert!(!p.get_folded());
    press(Key::Tab.into());
    press(" ".into());
    assert!(s.ui.get_library() && p.get_folded() && p.get_page()==LIST,"Space should hide the Library sidebar");
    press(Key::Return.into());
    assert!(s.ui.get_library() && !p.get_folded() && p.get_page()==LIST,"Enter should restore the Library sidebar");
}) }

#[test]
fn an_open_menu_keeps_keys_off_the_list() { alone("an_open_menu_keeps_keys_off_the_list", |dir| {
    use slint::platform::{Key,WindowEvent as W};
    file(&dir.join("knowledge.db"),dir,crate::load::now()-30,"shows","shows");
    let s=Stand::new(30);
    let p=s.page();
    let send=|event| { s.ui.window().dispatch_event(event); slint::platform::update_timers_and_animations(); };
    send(W::Resized{size:slint::LogicalSize::new(1280.,640.)});
    s.ui.invoke_focus_map();
    let press=|text:SharedString| {
        send(W::KeyPressed{text:text.clone()}); send(W::KeyReleased{text});
        s.settle();
    };
    press("t".into());
    assert!(p.get_sorting_open());
    press("j".into());
    assert_eq!(p.get_row(),0,"the list must not move behind the menu");
    press(Key::Tab.into()); press(Key::Tab.into()); press(Key::Return.into());
    assert!(!p.get_sorting_open() && p.get_page()==LIST && p.get_sort()==1);
    press("f".into());
    assert!(p.get_filters_open());
    press(Key::Escape.into());
    assert!(!p.get_filters_open());
    send(W::Resized{size:slint::LogicalSize::new(800.,600.)});
    press("a".into());
    assert!(p.get_floating() && p.get_actions_open(),"the menu needs a visible parent");
    press(Key::Escape.into());
    assert!(!p.get_actions_open() && p.get_floating());
    press(Key::Escape.into());
    assert!(!p.get_floating());
}) }

#[test]
fn pictures_match_the_approved_grid() { alone("pictures_match_the_approved_grid", |dir| {
    file(&dir.join("knowledge.db"),dir,crate::load::now()-30,"shows","shows");
    let s=Stand::new(35);
    let p=s.page();
    p.invoke_view(true);
    // Counted from the distinct left and top coordinates of the mockup's
    // .gridPics children in both themes. Check the live ListView page size.
    for (w,h,columns,rows) in [(1280,640,2,2),(1920,1040,2,2),(2560,1440,3,4)] {
        s.ui.window().dispatch_event(slint::platform::WindowEvent::Resized {
            size:slint::LogicalSize::new(w as f32,h as f32),
        });
        // A no-window stand has no automatic paint pass. Hit testing
        // creates Slint's lazy List and asks it to lay out the tiles.
        s.ui.window().dispatch_event(slint::platform::WindowEvent::PointerMoved {
            position:slint::LogicalPosition::new(w as f32 * 0.4,h as f32 * 0.35),
        });
        for _ in 0..3 {slint::platform::update_timers_and_animations();s.settle();}
        assert!(p.get_pictures());
        let across=p.get_grid_across();
        let capacity=p.get_page_capacity();
        println!("checked Pictures {w}x{h}, {across} columns and {} rows",capacity/across);
        assert_eq!((across,capacity),(columns,columns*rows),"Pictures {w}x{h}");
    }
}) }

/// The mark for copies stands after the title, never on it: with words marked or not, with a picture or not, and where the title is too long.
#[test]
fn the_copies_mark_stands_after_the_title() { alone("the_copies_mark_stands_after_the_title", |dir| {
    use crate::wgpu;
    file(&dir.join("knowledge.db"),dir,crate::load::now()-30,"shows","shows");
    let s=Stand::new(35);
    let p=s.page();
    p.set_picked(-1);
    let mut row=p.get_list().row_data(0).unwrap();
    (row.n,row.private,row.gone,row.say)=(0,false,false,Default::default());
    let photo=slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(&[90,120,200,255].repeat(42*20),42,20));
    let long="Choosing a fallback font for charts, tables, and navigation when the same interface has to work on a wall display and a small laptop outside";
    for (w,light) in [(1280,false),(1920,false),(1920,true),(2560,false)] {
        if light { light_fixture(&s.ui); p.set_light(true) }
        let h=640;
        s.ui.window().dispatch_event(slint::platform::WindowEvent::Resized {size:slint::LogicalSize::new(w as f32,h as f32)});
        let target=s._app.borrow().gpu.device.create_texture(&wgpu::TextureDescriptor {
            label:None,size:wgpu::Extent3d {width:w,height:h,depth_or_array_layers:1},mip_level_count:1,sample_count:1,dimension:wgpu::TextureDimension::D2,
            format:wgpu::TextureFormat::Rgba8Unorm,usage:wgpu::TextureUsages::RENDER_ATTACHMENT|wgpu::TextureUsages::COPY_SRC,view_formats:&[],
        });
        let shot=|r:&Row| {
            p.set_list(ModelRc::new(slint::VecModel::from(vec![r.clone()])));
            for _ in 0..2 { slint::platform::update_timers_and_animations(); s.win.draw(&target,(w,h)) }
            s._app.borrow().gpu.pixels(&target)
        };
        // The first and last column where two pictures differ.
        let differ=|a:&[u8],b:&[u8]| {
            let at=a.chunks(4).zip(b.chunks(4)).enumerate().filter(|(_,(a,b))| a!=b).map(|(i,_)| i as u32%w);
            at.fold((u32::MAX,0),|(l,r),x| (l.min(x),r.max(x)))
        };
        for pictured in [false,true] {
            p.set_thumbnails(ModelRc::new(slint::VecModel::from(vec![if pictured { photo.clone() } else { Default::default() }])));
            for (title,marked) in [("Ports",true),("Ports",false),(long,true)] {
                let say=|title:&str,copies| {
                    let mut r=row.clone();
                    (r.title,r.copies)=(title.into(),copies);
                    let bits:Vec<_>=if marked && title!="" { let (a,b)=title.split_at(2); [(a,true),(b,false)].map(|(t,m)| crate::Bit {t:t.into(),m}).into() } else { vec![] };
                    r.bits=ModelRc::new(slint::VecModel::from(bits));
                    shot(&r)
                };
                let (start,end)=differ(&say(title,1),&say("",1));
                let number=differ(&say(title,2),&say(title,3)).0;
                println!("checked: {w}, light {light}, picture {pictured}, marked {marked}, title from {start} to {end}, number at {number}");
                assert!(start<end && number<w,"nothing was drawn");
                if title==long { assert!(number+30>end,"the number is on the title") } else { assert!((end+20..end+50).contains(&number),"the mark isn't just after the title") }
            }
        }
    }
}) }

/// Ctrl 2 opens the Library and Ctrl 1 the map, also while he types in the box at the map's side. A plain 2 is his.
#[test]
fn the_two_views_open_while_he_types_at_the_side() { alone("the_two_views_open_while_he_types_at_the_side", |dir| {
    use slint::platform::{Key,PointerEventButton,WindowEvent as W};
    file(&dir.join("knowledge.db"),dir,crate::load::now()-30,"shows","shows");
    let s=Stand::new(35);
    s.ui.window().dispatch_event(W::Resized {size:slint::LogicalSize::new(1920.,1040.)});
    switch(&s.ui,false); s.settle();
    let press=|k:&str| for e in [W::KeyPressed{text:k.into()},W::KeyReleased{text:k.into()}] { s.ui.window().dispatch_event(e) };
    let mut y=110.;
    while s.ui.get_side_query()!="2" {
        assert!(y<260.,"the box at the side wasn't found");
        let (position,button)=(slint::LogicalPosition::new(90.,y),PointerEventButton::Left);
        for e in [W::PointerMoved{position},W::PointerPressed{position,button},W::PointerReleased{position,button}] { s.ui.window().dispatch_event(e) }
        press("2"); s.settle(); y+=12.;
    }
    assert!(!s.ui.get_library(),"a plain 2 is typed");
    let ctrl=SharedString::from(Key::Control);
    for (k,library) in [("2",true),("1",false)] {
        s.ui.window().dispatch_event(W::KeyPressed{text:ctrl.clone()}); press(k); s.ui.window().dispatch_event(W::KeyReleased{text:ctrl.clone()}); s.settle();
        assert_eq!(s.ui.get_library(),library,"Ctrl {k}");
    }
    assert_eq!(s.ui.get_side_query(),"2","neither one is typed");
}) }

/// The box itself is emptied while he's still in it, not only what's behind it.
#[test]
fn the_box_at_the_side_empties_when_its_name_turns_private() { alone("the_box_at_the_side_empties_when_its_name_turns_private", |dir| {
    use slint::platform::{PointerEventButton,WindowEvent as W};
    file(&dir.join("knowledge.db"),dir,crate::load::now()-30,"shows","shows");
    let s=Stand::new(35);
    s.ui.window().dispatch_event(W::Resized {size:slint::LogicalSize::new(1920.,1040.)});
    switch(&s.ui,false); s.settle();
    let press=|k:&str| for e in [W::KeyPressed{text:k.into()},W::KeyReleased{text:k.into()}] { s.ui.window().dispatch_event(e) };
    let mut y=110.;
    while s.ui.get_side_query()!="z" {
        assert!(y<260.,"the box at the side wasn't found");
        let (position,button)=(slint::LogicalPosition::new(90.,y),PointerEventButton::Left);
        for e in [W::PointerMoved{position},W::PointerPressed{position,button},W::PointerReleased{position,button}] { s.ui.window().dispatch_event(e) }
        press("z"); s.settle(); y+=12.;
    }
    for k in ["e","b","r","a"] { press(k) }
    s.settle();
    let open=s._app.borrow().tree.clone();
    let i=open.find(key(HID)).unwrap() as usize;
    crate::window::bring(&s.ui,&s._app,Some(open.clone())); s.settle();
    assert_eq!((s.ui.get_side_query().as_str(),s._app.borrow().steer.sidebar.query.as_str()),("zebra","zebra"),"nothing turned private");
    let mut shut=open; shut.nodes[i].hidden=true;
    crate::window::bring(&s.ui,&s._app,Some(shut)); s.settle();
    assert_eq!((s.ui.get_side_query().as_str(),s._app.borrow().steer.sidebar.query.as_str()),("",""));
}) }

// ------------------------------------------------------------------ who opened a report

/// A made-up log of opens. `since` is when counting began, and each open is a report, when, an app, and a chat.
fn lend(dir: &Path, since: i64, rows: &[(i64, i64, &str, &str)]) {
    let part = dir.join("loans.part");
    let _ = std::fs::remove_file(&part);
    let mut sql = format!("create table shown(report integer, at integer, tool text, chat text); create table shown_about(made integer, since integer); insert into shown_about values({since},{since});");
    for (report, at, tool, chat) in rows { sql += &format!("insert into shown values({report},{at},'{tool}','{chat}');") }
    Db::make(&part, &sql);
    std::fs::rename(part, dir.join("loans.db")).unwrap();
}
const OPEN: &str = "chat:made-up:open";
const HID: &str = "chat:made-up:hid";
impl Stand {
    /// What the timer does every few seconds.
    fn look(&self) { refresh(&library().unwrap(), &self.ui); self.settle() }
    fn rows(&self) -> Vec<Row> { self.page().get_list().iter().collect() }
    /// Nothing on the page may claim that nobody opened something.
    fn honest(&self, at: &str) { let w = words(&self.page()).to_lowercase(); for no in ["nobody", "no one", "never opened"] { assert!(!w.contains(no), "{at}: {no}") } }
}

#[test]
fn usage_says_who_opened_a_report_last() { alone("usage_says_who_opened_a_report_last", |dir| {
    let t = crate::load::now();
    let db = dir.join("knowledge.db");
    file(&db, dir, t - 120, "shows", "private");
    let all = [(1, t - 100, "Claude", OPEN), (1, t - 200, "Claude", OPEN), (1, t - 400, "Codex", "chat:made-up:new"), (3, t - 50, "Claude", HID), (3, t - 60, "Claude", HID), (3, t - 300, "Claude", OPEN), (77, t - 10, "Claude", OPEN)];
    lend(dir, t - 5000, &all);
    let s = Stand::new(60);
    let p = s.page();
    p.invoke_place(GO, USED); s.settle();
    assert!(p.get_reports() && p.get_listing() && !p.get_grid());
    assert_eq!((p.get_page(), p.get_detail(), p.get_list_name().as_str()), (USED, 1, "Usage"));
    // The most opened first. A tie goes to the one opened last, and that was by a private chat.
    let r = s.rows();
    assert_eq!(r.iter().map(|r| (r.title.to_string(), r.opens.to_string(), r.by.to_string(), r.by_tool.to_string(), r.by_hidden)).collect::<Vec<_>>(), [
        ("Plain ropes".into(), "3".into(), data::HIDDEN.into(), String::new(), true),
        ("Plain masts".into(), "3".into(), "Shelf builder".into(), "Claude".into(), false)]);
    assert!(r[1].last.contains(&crate::load::clock(t - 100)), "{}", r[1].last);
    let who = || p.get_openers().iter().map(|w| (w.name.to_string(), w.note.to_string(), w.chat.to_string(), w.sure)).collect::<Vec<_>>();
    // A private chat has one line however often it came, with no app, time, or way in.
    assert_eq!((p.get_picked_id(), p.get_open_count().as_str()), (3, "3"));
    let v = who();
    assert_eq!(v.len(), 2);
    assert_eq!(v[0], (data::HIDDEN.into(), String::new(), String::new(), false));
    assert_eq!((v[1].0.as_str(), v[1].2.as_str(), v[1].3), ("Shelf builder", OPEN, true));
    assert!(p.get_open_last().contains("Counting began"));
    p.invoke_move_row(1); s.settle();
    let v = who();
    assert_eq!(v.iter().map(|w| w.0.as_str()).collect::<Vec<_>>(), ["Shelf builder", "A chat, title not read yet"]);
    assert_eq!(v[1].2, "", "no way to a chat whose title nobody has read");
    assert!(!words(&p).contains("Zebra chat") && !words(&p).contains(HID));
    s.honest("opened");
    // The numbers at the side are the same opens.
    assert!(p.get_places().iter().any(|l| l.name == "Most opened today") || data::midnight(t, 0) > t - 400);

    p.invoke_pick_sort(2); assert_eq!(s.rows()[0].title, "Plain masts");
    p.invoke_pick_sort(1); assert_eq!(s.rows()[0].title, "Plain ropes");
    p.invoke_search("masts".into()); s.settle();
    assert!(p.get_reports());
    assert_eq!(s.rows().iter().map(|r| r.title.to_string()).collect::<Vec<_>>(), ["Plain masts"]);
    p.invoke_search("".into()); s.settle();

    p.invoke_pick_open_tab(2); s.settle();
    let r = s.rows();
    assert_eq!((r.len(), r[0].title.as_str(), r[0].opens.as_str(), r[0].last.as_str(), r[0].by.as_str()), (1, "Zebra report", "No record", "None", ""));
    assert_eq!((p.get_period(), p.get_open_head().as_str(), p.get_openers().row_count()), (-1, "Not opened", 0));
    assert!(p.get_list_note().starts_with("No open on record since ") && p.get_open_last().starts_with("There’s no open on record since "));
    s.honest("not opened");
    p.invoke_pick_open_tab(1); s.settle();
    assert_eq!(p.get_list().row_count(), 0);
    p.invoke_pick_open_tab(0); s.settle();

    // The chat leads to what it used, and back. The chip and Clear all lead to the whole table, and the sidebar leads back here.
    p.invoke_chat(OPEN.into()); s.settle();
    assert_eq!((p.get_page(), p.get_reports()), (LIST, false));
    p.invoke_back(); s.settle(); assert!(p.get_reports());
    p.invoke_place(KIND, ALL as i32); s.settle(); assert!(!p.get_reports() && p.get_page() == USED && p.get_used().row_count() > 0);
    p.invoke_place(GO, USED); s.settle(); assert!(p.get_reports());
    p.invoke_place(RESET, 0); s.settle(); assert!(!p.get_reports() && p.get_page() == USED);

    // A private report has no row and no title. Its opens are one number.
    p.invoke_place(GO, USED); s.settle();
    file(&db, dir, t - 60, "private", "private");
    lend(dir, t - 5000, &[&all[..], &[(2, t - 20, "Claude", OPEN), (2, t - 30, "Claude", HID)]].concat());
    s.look(); p.invoke_take_fresh(); s.settle();
    assert_eq!(p.get_list().row_count(), 2);
    assert!(p.get_list_note().ends_with("Private reports were opened twice in all."), "{}", p.get_list_note());
    s.clean("a private report");
}) }

#[test]
fn without_a_record_of_opens_usage_says_so() { alone("without_a_record_of_opens_usage_says_so", |dir| {
    let t = crate::load::now();
    file(&dir.join("knowledge.db"), dir, t - 120, "shows", "shows");
    let s = Stand::new(60);
    let p = s.page();
    let log = dir.join("loans.db");
    p.invoke_place(GO, USED); s.settle();
    let none = |at: &str, say: &str| {
        for tab in [0, 1, 2, 3] {
            p.invoke_pick_open_tab(tab); s.settle();
            assert!(p.get_list_note().contains(say), "{at}, tab {tab}: {}", p.get_list_note());
            assert_eq!((p.get_list().row_count(), p.get_openers().row_count()), (0, 0), "{at}");
            s.honest(at);
        }
        p.invoke_pick_open_tab(0); s.settle();
    };
    none("missing", "no record yet");
    std::fs::write(&log, "").unwrap(); s.look();
    none("empty", "no record yet");
    std::fs::remove_file(&log).unwrap();
    Db::make(&log, "create table shown(report integer, at integer, tool text, chat text); create table shown_about(made integer, since integer);"); s.look();
    none("nothing counted yet", "no record yet");
    std::fs::write(&log, vec![7u8; 5000]).unwrap(); s.look();
    none("damaged", "can’t be read right now");
    std::fs::write(dir.join("loans.db-health"), "{}").unwrap(); s.look();
    none("damaged, and the scan failed", "The last scan of the chats failed.");
    std::fs::remove_file(&log).unwrap();
    // A good log that's behind still shows, and says it's behind.
    lend(dir, t - 5000, &[(1, t - 100, "Claude", OPEN)]); s.look();
    assert_eq!(s.rows()[0].by, "Shelf builder");
    for tab in [2, 1, 3, 0] {
        p.invoke_pick_open_tab(tab); s.settle();
        assert!(p.get_list_note().contains("the newest opens are missing"), "tab {tab}");
        assert!(p.get_list().row_count() == 0 || p.get_open_last().contains("the newest opens are missing"), "tab {tab}");
    }
    std::fs::remove_file(dir.join("loans.db-health")).unwrap(); s.look();
    assert!(!p.get_list_note().contains("missing. The last") && !p.get_list_note().contains("failed"));
}) }

#[test]
fn a_chat_that_turns_private_leaves_the_opens() { alone("a_chat_that_turns_private_leaves_the_opens", |dir| {
    let t = crate::load::now();
    let db = dir.join("knowledge.db");
    file(&db, dir, t - 120, "shows", "shows");
    lend(dir, t - 5000, &[(1, t - 100, "Claude", HID)]);
    let s = Stand::new(60);
    let p = s.page();
    p.invoke_place(GO, USED); s.settle();
    assert_eq!((s.rows()[0].by.as_str(), p.get_openers().row_data(0).unwrap().name.as_str()), ("Zebra chat", "Zebra chat"));
    // Its card on the map is hidden, though the Library's file hasn't heard yet.
    let i = s._app.borrow().tree.find(key(HID)).unwrap() as usize;
    s._app.borrow_mut().tree.nodes[i].hidden = true;
    // Nothing here is a click. The look every few seconds finds it, and so does a new map, below.
    s.look();
    assert_eq!((s.rows()[0].by.as_str(), p.get_openers().row_data(0).unwrap().name.as_str(), p.get_openers().row_data(0).unwrap().chat.as_str()), (data::HIDDEN, data::HIDDEN, ""));
    assert!(!words(&p).contains("Zebra chat"));
    s._app.borrow_mut().tree.nodes[i].hidden = false;
    s.look();
    assert_eq!(s.rows()[0].by, "Zebra chat");
    // The same when it's what the chat is in that's hidden.
    let par = s._app.borrow().tree.nodes[i].par as usize;
    s._app.borrow_mut().tree.nodes[par].hidden = true;
    s.look();
    assert_eq!((s.rows()[0].by.as_str(), p.get_openers().row_data(0).unwrap().name.as_str(), p.get_openers().row_data(0).unwrap().chat.as_str()), (data::HIDDEN, data::HIDDEN, ""));
    assert!(!words(&p).contains("Zebra chat"));
    s._app.borrow_mut().tree.nodes[par].hidden = false;
    // And an ordinary chat in an ordinary place still has its name.
    s.look();
    assert_eq!((s.rows()[0].by.as_str(), p.get_openers().row_data(0).unwrap().name.as_str()), ("Zebra chat", "Zebra chat"));
    // A new map says so at once, with no look in between: the chat, then what it's in, and then all the names taken away.
    let open = s._app.borrow().tree.clone();
    let row = || (s.rows()[0].by.to_string(), p.get_openers().row_data(0).unwrap().name.to_string(), p.get_openers().row_data(0).unwrap().chat.to_string());
    for hide in [Some(i), Some(par), None] {
        let shut = hide.map(|n| { let mut t = open.clone(); t.nodes[n].hidden = true; t });
        crate::window::bring(&s.ui, &s._app, shut);
        assert_eq!(row(), (data::HIDDEN.into(), data::HIDDEN.into(), String::new()), "{hide:?}");
        assert!(!words(&p).contains("Zebra chat"), "{hide:?}");
        crate::window::bring(&s.ui, &s._app, Some(open.clone()));
        assert_eq!((row().0.as_str(), row().1.as_str()), ("Zebra chat", "Zebra chat"), "{hide:?}");
    }
    // The same map again leaves the very same list, so nothing is drawn twice.
    let was = library().unwrap().borrow().lines.clone().unwrap();
    crate::window::bring(&s.ui, &s._app, Some(open.clone()));
    assert!(Rc::ptr_eq(&was, library().unwrap().borrow().lines.as_ref().unwrap()));
    // The file says so. Nothing waits for a click.
    file(&db, dir, t - 60, "shows", "private");
    s.look();
    assert_eq!(s.rows()[0].by, data::HIDDEN);
    assert!(!words(&p).contains("Zebra chat"));
}) }

/// Every other place that says a chat's name. A map that hides it, or that can't be read, or that's an old one, takes the name
/// away while he looks at it. Nothing in here clicks after a page is up.
#[test]
fn a_name_the_map_hides_leaves_every_page_with_no_click() { alone("a_name_the_map_hides_leaves_every_page_with_no_click", |dir| {
    let t = crate::load::now();
    for n in 1..=3 { std::fs::write(dir.join(format!("{n}.md")), format!("# Plain {n}\n\nAbout it.\n")).unwrap() }
    file(&dir.join("knowledge.db"), dir, t - 120, "shows", "shows");
    lend(dir, t - 5000, &[(1, t - 100, "Claude", HID), (3, t - 90, "Claude", OPEN)]);
    let s = Stand::new(100);
    let p = s.page();
    let at = |id: i64| library().unwrap().borrow().desk.books.at.get(&id).copied().unwrap() as i32;
    let i = s._app.borrow().tree.find(key(HID)).unwrap() as usize;
    let par = s._app.borrow().tree.nodes[i].par as usize;
    let open = s._app.borrow().tree.clone();
    let shut = |n: usize| { let mut t = open.clone(); t.nodes[n].hidden = true; t };
    // The chat with a card, and one the map has no card for.
    let has = |n: &str| words(&p).contains(n);
    let (card, none) = ("Zebra chat", "Shelf builder");
    let mut seen = [0, 0];
    for page in ["list", "chat", "other chat", "report", "usage", "every kind", "check"] {
        match page {
            "list" => { p.invoke_go(LIST); s.settle(); p.invoke_pick(at(1)) }
            "chat" => p.invoke_chat(HID.into()),
            "other chat" => p.invoke_chat(OPEN.into()),
            "report" => p.invoke_read(at(1)),
            "usage" => p.invoke_place(GO, USED),
            "every kind" => p.invoke_act("who".into()),
            _ => p.invoke_go(ORDER),
        }
        s.settle();
        // The pages he was on before this one keep their words until something is hidden, so that comes first.
        crate::window::bring(&s.ui, &s._app, None);
        crate::window::bring(&s.ui, &s._app, Some(open.clone()));
        s.settle();
        let was = (has(card), has(none));
        assert!(was.0 || was.1, "{page} has no name to hide");
        seen[0] += was.0 as u32; seen[1] += was.1 as u32;
        for how in ["the card", "what it's in", "no map", "an old map"] {
            let at = format!("{page}, {how}");
            match how {
                "the card" => crate::window::bring(&s.ui, &s._app, Some(shut(i))),
                "what it's in" => crate::window::bring(&s.ui, &s._app, Some(shut(par))),
                "no map" => crate::window::bring(&s.ui, &s._app, None),
                // It still shows the last map's cards, so those keep their names, as they do on the map.
                _ => { s._app.borrow_mut().saved = Some(t - 900); heard(&s.ui) }
            }
            if how != "an old map" { assert!(!has(card), "{at}: the name is still there") }
            // The list of a chat that's hidden is empty, so there's no report beside it to say who used it.
            if !how.contains("map") { assert!(page == "chat" || has(none) == was.1, "{at}: the other chat") } else { assert!(!has(none), "{at}: a chat nobody can confirm") }
            s.settle();
            if how != "an old map" { assert!(!has(card), "{at}: the name came back") }
            if how.contains("map") { assert!(!has(none), "{at}: a chat nobody can confirm came back") }
            // A way to the chat goes with its name.
            if how != "an old map" { assert!(!p.get_has_chat() || p.get_picked_id() != 1, "{at}: the way to it"); assert!(!p.get_who().iter().chain(p.get_openers().iter()).any(|w| w.chat == HID), "{at}: a link to it") }
            s._app.borrow_mut().saved = None;
            crate::window::bring(&s.ui, &s._app, Some(open.clone()));
            s.settle();
            assert!(has(card) == was.0 && (page == "chat" || has(none) == was.1), "{at}: back again");
        }
    }
    println!("checked names on every page: {seen:?}");
    assert!(seen[0] >= 5 && seen[1] >= 3, "{seen:?}");
}) }

/// A name that goes takes nothing else with it: not his row, how far down he is, a menu that's open, or what he's typing.
#[test]
fn a_name_that_goes_leaves_him_where_he_is() { alone("a_name_that_goes_leaves_him_where_he_is", |dir| {
    use slint::platform::{Key, WindowEvent as W};
    crowd(dir);
    let db = dir.join("knowledge.db");
    std::fs::write(dir.join("focus.md"), "# Heading\n\nRead this.\n\n## Body\n\nDone.").unwrap();
    let (hash, path, t) = (data::sha(&dir.join("focus.md")).unwrap(), dir.join("focus.md").to_string_lossy().replace('\\', "/"), crate::load::now() - 300);
    Db::make(&db, &format!("alter table pieces add column sha256 text; update pieces set path='{path}',sha256='{hash}',project='Harbor',made_in='{HID}' where private=0 and gone=0; insert into uses select id,{t},'opened','{HID}','Zebra chat',0,'Claude',1 from pieces where private=0"));
    lend(dir, t - 5000, &(1..=140).map(|id| (id, t - id, "Claude", HID)).collect::<Vec<_>>());
    let s = Stand::new(50);
    let p = s.page();
    let press = |k: SharedString| { for e in [W::KeyPressed { text: k.clone() }, W::KeyReleased { text: k }] { s.ui.window().dispatch_event(e) } s.settle(); slint::platform::update_timers_and_animations() };
    let open = s._app.borrow().tree.clone();
    let i = open.find(key(HID)).unwrap() as usize;
    let place = || format!("{:?}", ((p.get_page(), p.get_picked_id(), p.get_row(), p.get_list_y(), p.get_grid_y(), p.get_top_part(), p.get_top_off()), (p.get_typed(), p.get_typing(), p.get_list().row_count(), p.get_detail()),
        (p.get_actions_open(), p.get_filters_open(), p.get_sorting_open(), p.get_keys_open(), p.get_side_menu(), p.get_reader_panel()), library().unwrap().borrow().browse.text.clone()));
    let deep = || { let n = p.get_list().row_count(); let row = (n / 4..n).find(|i| !p.get_list().row_data(*i).unwrap().gone).unwrap(); p.invoke_move_row(row as i32 - p.get_row()); s.settle(); p.set_list_y(-600.) };
    for at in ["a list", "an open menu", "typing", "the side's box", "reading", "usage"] {
        match at {
            "a list" => deep(),
            "an open menu" => press("a".into()),
            "typing" => { press(Key::Escape.into()); press("/".into()); for k in ["P", "l", "a"] { press(k.into()) } assert!(p.get_typing() && p.get_typed() == "Pla", "{}", place()) }
            "the side's box" => { press(Key::Escape.into()); p.invoke_clear(); s.settle(); library().unwrap().borrow_mut().browse.text = "ha".into(); deep() }
            "reading" => press(Key::Return.into()),
            _ => { p.invoke_place(GO, USED); s.settle(); deep() }
        }
        assert!(words(&p).contains("Zebra chat"), "{at} has no name to hide");
        let was = place();
        let lines = library().unwrap().borrow().lines.clone();
        let mut t = open.clone(); t.nodes[i].hidden = true;
        crate::window::bring(&s.ui, &s._app, Some(t));
        assert!(!words(&p).contains("Zebra chat"), "{at}");
        assert_eq!(place(), was, "{at}, at once");
        s.settle(); slint::platform::update_timers_and_animations();
        assert_eq!(place(), was, "{at}, and after");
        // A list with no chat's name in it is the very same one.
        if matches!(at, "a list" | "an open menu" | "typing" | "the side's box") { assert!(Rc::ptr_eq(lines.as_ref().unwrap(), library().unwrap().borrow().lines.as_ref().unwrap()), "{at}: the list was made again") }
        crate::window::bring(&s.ui, &s._app, Some(open.clone()));
        s.settle();
        assert_eq!(place(), was, "{at}, and back");
    }
    // What the look costs with 6,000 chats, all with a card, when nothing changed.
    let time = crate::load::now();
    let thing = |id: String, parent: &str, name: String, kind| Thing { id, parent: (!parent.is_empty()).then(|| parent.into()), kind, state: "idle", name, proof: "sample", source: "fixture".into(), time, facts: vec![] };
    let map = Map { version: 1, time, privacy_digest: None, sources: Default::default(), links: Default::default(), counts: Default::default(), homes: Default::default(), paths: Default::default(),
        things: [thing("pc".into(), "", "PC".into(), "pc"), thing("projects".into(), "pc", "Projects".into(), "area"), thing("Harbor".into(), "projects", "Harbor".into(), "project")].into_iter()
            .chain((0..6000).map(|n| thing(format!("chat:made-up:{n}"), "Harbor", format!("Chat {n}"), "chat"))).collect::<Vec<_>>().into() };
    s._app.borrow_mut().tree = grow(&map, &mut Before::default());
    let l = library().unwrap(); let mut l = l.borrow_mut();
    l.desk = Rc::new(Desk { books: Arc::new(Books { names: (0..6000).map(|n| (format!("chat:made-up:{n}"), format!("Chat {n}"))).collect(), ..Default::default() }), tiles: vec![], now: time });
    assert!(l.rename());
    let t = Instant::now();
    for _ in 0..200 { assert!(!l.rename()) }
    println!("checked the names of 6,000 chats in {:.0} microseconds", t.elapsed().as_secs_f64() * 1e6 / 200.);
}) }

#[test]
fn a_newer_log_of_opens_goes_straight_in() { alone("a_newer_log_of_opens_goes_straight_in", |dir| {
    let t = crate::load::now();
    file(&dir.join("knowledge.db"), dir, t - 120, "shows", "shows");
    lend(dir, t - 5000, &[(1, t - 100, "Claude", OPEN)]);
    let s = Stand::new(60);
    let p = s.page();
    p.invoke_place(GO, USED); s.settle();
    assert_eq!(s.rows().len(), 1);
    // The list the rows are in stays the same one while nothing changed, so nothing is drawn again.
    let was = library().unwrap().borrow().lines.clone().unwrap();
    s.look();
    assert!(Rc::ptr_eq(&was, library().unwrap().borrow().lines.as_ref().unwrap()));
    lend(dir, t - 5000, &[(1, t - 100, "Claude", OPEN), (3, t - 90, "Codex", OPEN), (3, t - 80, "Codex", OPEN)]);
    s.look();
    assert_eq!(s.rows().iter().map(|r| r.opens.to_string()).collect::<Vec<_>>(), ["2", "1"]);
    assert_eq!((p.get_picked_id(), p.get_fresh().as_str()), (1, ""), "he stays on the one he picked");
}) }

/// Usage, Findings, Index, and the reader have no arrows, theme, or shortcuts button of their own. Each has to be a key or one page away.
#[test]
fn older_pages_reach_every_button() { alone("older_pages_reach_every_button", |dir| {
    use slint::platform::{Key,PointerEventButton,WindowEvent as W};
    crowd(dir);
    let db=dir.join("knowledge.db");
    std::fs::write(dir.join("focus.md"),"# Heading\n\nRead this.\n\n## Body\n\nDone.").unwrap();
    let hash=data::sha(&dir.join("focus.md")).unwrap();
    let path=dir.join("focus.md").to_string_lossy().replace('\\',"/");
    Db::make(&db,&format!("alter table pieces add column sha256 text; update pieces set path='{path}',sha256='{hash}',project='Harbor',made_in='chat:made-up:hid' where private=0 and gone=0"));
    let s=Stand::new(50);
    let p=s.page();
    let press=|k:SharedString| {
        for e in [W::KeyPressed{text:k.clone()},W::KeyReleased{text:k}] { s.ui.window().dispatch_event(e) }
        s.settle(); slint::platform::update_timers_and_animations();
    };
    let with_alt=|k:Key| {
        let alt=SharedString::from(Key::Alt);
        s.ui.window().dispatch_event(W::KeyPressed{text:alt.clone()}); press(k.into());
        s.ui.window().dispatch_event(W::KeyReleased{text:alt});
    };
    let side=|button| {
        let position=slint::LogicalPosition::new(700.,400.);
        for e in [W::PointerMoved{position},W::PointerPressed{position,button},W::PointerReleased{position,button}] { s.ui.window().dispatch_event(e) }
        s.settle();
    };
    for page in [USED,FINDS,ORDER,READ] {
        let go=|| { if page==READ { p.invoke_read(p.get_list().row_data(0).unwrap().n) } else if page==USED { p.invoke_place(GO,USED) } else { p.invoke_go(page) } s.settle(); assert_eq!(p.get_page(),page); };
        p.invoke_place(GO,LIST); s.settle(); go();
        press("?".into()); assert!(p.get_keys_open(),"no shortcuts on page {page}");
        press(Key::Escape.into()); assert!(!p.get_keys_open()); assert_eq!(p.get_page(),page);
        for back in 0..4 {
            match back { 0=>press(Key::Escape.into()),1=>press(Key::Backspace.into()),2=>with_alt(Key::LeftArrow),_=>side(PointerEventButton::Back) }
            assert_eq!(p.get_page(),LIST,"way back {back} from page {page}");
            if back%2==0 { with_alt(Key::RightArrow) } else { side(PointerEventButton::Forward) }
            assert_eq!(p.get_page(),page,"forward again after way back {back}");
        }
        // The theme button is on All items, which the side always has.
        let light=s.ui.get_light();
        p.invoke_place(GO,LIST); s.settle(); assert_eq!(p.get_page(),LIST);
        s.ui.invoke_theme(); s.settle(); assert_ne!(s.ui.get_light(),light);
    }
}) }

// The only named examples live in this off-screen test. The shipping page reads the index.
#[test]
fn research_journey() { alone("research_journey", |dir| {
    let db = dir.join("knowledge.db");
    let t = crate::load::now()-20;
    std::fs::write(dir.join("1.md"),"# Synthetic browser trial\n\nThe clean profile passed.").unwrap();
    std::fs::write(dir.join("3.md"),"# Synthetic implementation\n\nInteractive checks.").unwrap();
    file(&db,dir,t,"private","shows");
    Db::make(&db,r#"
        update pieces set title='Synthetic browser trial' where id=1;
        update pieces set title='Synthetic implementation' where id=3;
        insert into finds values('pw',1,'Area: Browser testing | Workload: Windows · interactive websites | Tool: Playwright | Runs screen checks in a clean profile. No matched trial with Kitesurf. | Next: Keep for interactive tests. | Reopen: A challenger handles the same workflows with less time or memory. | Source: https://example.org/testing','in use','','3.md');
        insert into finds values('blood',1,'Area: Browser testing | Workload: Windows · interactive websites | Tool: Blood Browser | Stage: Tested | Conditions: Windows desktop | Result: Fewer resources, but no isolated profiles. | Reopen: Windows support changes. | History: Previous trial winner on static pages | Proof: https://example.org/proof | Follow-up: https://example.org/follow','turned down','Missing isolation','');
        insert into finds values('kite',1,'Area: Browser testing | Workload: Windows · interactive websites | Tool: Kitesurf | Stage: Read only | Documentation describes short tasks. No local trial. | Next: Compare extraction separately.','to decide','','');
        insert into finds values('speed',1,'Area: Browser testing | Workload: Windows · interactive websites | Tool: Bloodwright | Stage: Read only | The speed test did not launch a browser.','turned down','No browser workload','');
        insert into finds values('search',null,'Area: Report search | Workload: First five results | Tool: Meaning search | Verdict: Trial winner | Against: Word search | Conditions: 32 questions | Result: 17 versus 4. | Compared: 2026-12-28','in use','','');
        insert into finds values('words',null,'Area: Report search | Workload: First five results | Tool: Word search | Stage: Tested | Result: 4 of 32','turned down','Lower recall','');
        insert into finds values('shots',null,'Area: Screen checks | Workload: Detect faults | Tool: Screenshot review | Verdict: Trial winner | Against: Element checks | Conditions: Four runs | Result: All seven detected with no false alarms | Compared: 2026-12-29','in use','','');
        insert into finds values('elements',null,'Area: Screen checks | Workload: Detect faults | Tool: Element checks | Stage: Tested','turned down','One false alarm','');
        insert into finds values('dates',null,'Area: Library history | Workload: Find by date | Tool: Date list | Trade-off: Fewer steps but lower recall.','in use','','');
        insert into finds values('log',null,'Area: Library history | Workload: Find by date | Tool: Loglines | Stage: Tested','turned down','More steps','');
        insert into finds values('ask',null,'Area: Public page extraction | Workload: Extract visible text | Tool: Choose a baseline | Next: Compare the same public pages.','to decide','','');
        insert into finds values('extract',null,'Area: Public page extraction | Workload: Extract visible text | Tool: Kitesurf | Stage: Read only | No matched trial.','waiting','','');
        insert into finds values('orphan',998,'Missing secret','to decide','','');
    "#);
    let s=Stand::new(35);
    let p=s.page();
    let action=|key:&str,n| { p.invoke_research_action(key.into(),n); s.settle(); };
    let find=|text:&str| { p.invoke_search(text.into()); s.settle(); };
    let picture=|name:&str| {
        let Some(dst)=std::env::var_os("RESEARCH_SHOTS") else {return};
        use crate::wgpu;
        let size=s.ui.window().size();
        let (w,h)=(size.width,size.height);
        s.ui.window().dispatch_event(slint::platform::WindowEvent::Resized {size:slint::LogicalSize::new(w as f32,h as f32)});
        let target=s._app.borrow().gpu.device.create_texture(&wgpu::TextureDescriptor {
            label:Some("Research comparison"),size:wgpu::Extent3d{width:w,height:h,depth_or_array_layers:1},mip_level_count:1,sample_count:1,dimension:wgpu::TextureDimension::D2,
            format:wgpu::TextureFormat::Rgba8Unorm,usage:wgpu::TextureUsages::RENDER_ATTACHMENT|wgpu::TextureUsages::COPY_SRC,view_formats:&[],
        });
        for _ in 0..3 {s.settle(); slint::platform::update_timers_and_animations(); s.win.draw(&target,(w,h));}
        s._app.borrow().gpu.save(&target,&Path::new(&dst).join(format!("{name}-{w}x{h}.png")));
    };
    p.invoke_place(GO,RESEARCH); s.settle();
    assert_eq!(p.get_page(),RESEARCH);
    assert_eq!(p.get_research_rows().row_count(),5);
    assert_eq!(p.get_research_detail().tool,"Playwright");
    assert_eq!(p.get_research_rows().row_data(0).unwrap().status,"Current default");
    assert_eq!(p.get_alternatives().row_count(),4);
    assert!(p.get_research_detail().implementation && p.get_research_detail().source);
    picture("areas");
    if s.ui.window().size().width == 1280 {
        use slint::platform::{PointerEventButton, WindowEvent as W};
        let click=|x,y| {
            let position=slint::LogicalPosition::new(x,y);
            let button=PointerEventButton::Left;
            for e in [W::PointerMoved{position},W::PointerPressed{position,button},W::PointerReleased{position,button}] {
                s.ui.window().dispatch_event(e);
            }
            s.settle(); slint::platform::update_timers_and_animations();
        };
        click(980.,240.); assert_eq!(p.get_research_detail().tool,"Kitesurf");
        click(1190.,28.); assert!(p.get_pipeline());
        click(810.,76.); assert!(p.get_period_open());
        click(804.,178.); assert_eq!(p.get_research_filter(),2);
        click(533.,121.); assert_eq!(p.get_research_sort(),2);
        click(310.,157.); assert_eq!(p.get_research_at(),0);
        click(856.,284.); assert!(!p.get_pipeline());
    }
    action("source",0); assert!(p.get_note().contains("Would open https://example.org/testing"));
    action("implementation",0); assert_eq!(p.get_page(),READ);
    assert!(words(&p).contains("Synthetic implementation"));
    p.invoke_back();s.settle();assert_eq!(p.get_page(),RESEARCH);
    find("KITESURF");
    assert_eq!(p.get_research_rows().row_count(),2);
    assert_eq!(p.get_research_detail().stage,"Read only");
    action("mode",1); action("filter",2);
    assert_eq!(p.get_research_rows().row_count(),2);
    action("sort",2); action("sort",2);
    assert_eq!(p.get_research_rows().row_data(0).unwrap().second,"Public page extraction");
    picture("pipeline");
    action("alternative",p.get_alternatives().row_data(1).unwrap().id);
    assert!(p.get_typed().is_empty() && p.get_research_filter()==0);
    assert!(p.get_research_detail().trace.contains("Previous trial winner"));
    action("proof",0); assert!(p.get_note().contains("Would open https://example.org/proof"));
    action("follow",0); assert!(p.get_note().contains("Would open https://example.org/follow"));
    assert!(!p.get_research_detail().source);
    action("report",0);assert_eq!(p.get_page(),READ);
    p.invoke_back();s.settle();assert_eq!(p.get_research_detail().tool,"Blood Browser");
    action("mode",0);action("filter",2);assert_eq!(p.get_research_rows().row_count(),2);
    assert!(p.get_research_detail().trace.contains("2026-12-28"));
    action("filter",3);assert_eq!(p.get_research_rows().row_count(),1);
    action("filter",4);assert_eq!(p.get_research_rows().row_data(0).unwrap().second,"No winner");
    find("Zebra");assert_eq!(p.get_research_at(),-1);
    assert!(p.get_research_detail().tool.is_empty() && p.get_alternatives().row_count()==0);
    action("reset",0);assert!(!p.get_pipeline());
    action("step",1);assert_eq!(p.get_research_detail().tool,"Meaning search");
    action("reset",0);assert_eq!(p.get_research_detail().tool,"Playwright");
    std::fs::write(dir.join("1.md"),"# Changed since review").unwrap();
    action("report",0); assert_eq!(p.get_page(),RESEARCH);assert!(p.get_note().contains("No checked"));
    Db::make(&db,"delete from finds where id='pw'; update about set made=made+1;");
    read();s.settle();assert!(!words(&p).contains("Playwright"));
    Db::make(&db,"update pieces set private=1 where id=1; update about set made=made+1;");
    read();s.settle();assert!(!words(&p).contains("Blood Browser"));assert_eq!(p.get_research_rows().row_count(),4);
    Db::make(&db,"update about set private_ready=0;");
    read();s.settle();assert_eq!(p.get_research_rows().row_count(),0);
    assert!(p.get_research_detail().proof.is_empty() && p.get_alternatives().row_count()==0);
}) }
