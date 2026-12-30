//! What each step from a newer map to a new picture costs, on a made-up map about the size of a real one.
//! `cargo test --release cost -- --ignored --nocapture --test-threads 1` says it. Everything in it is invented.

use super::*;
use crate::load::{Before, grow, trust};
use collect::{Fact, Map, Source, Thing};
use std::collections::BTreeMap;

fn fact(key: &str, value: serde_json::Value, time: i64) -> Fact { Fact { key: key.into(), value, source: "t3".into(), time, reason: None } }

/// Synthetic mix of files, projects, images and work in progress.
pub(crate) fn made_up_map(now: i64) -> Map {
    let mut things = Vec::with_capacity(70_000);
    let mut paths = HashMap::new();
    let mut put = |id: String, parent: &str, kind: &'static str, name: String, state: &'static str, source: &str, time: i64, facts: Vec<Fact>| things.push(Thing { proof: "sample", id, parent: (!parent.is_empty()).then(|| parent.into()), kind, name, state, source: source.into(), time, facts });
    put("pc".into(), "", "pc", "This PC".into(), "snapshot", "map", now, vec![]);
    for a in ["projects", "life", "archives", "tools", "notes", "programs", "laptop", "unlinked"] { put(a.into(), "pc", "area", a.into(), "area", "map", now, vec![]) }
    for p in 0..60 { put(format!("t3:demo:p{p}"), "projects", "project", format!("Project {p}"), "unknown", "t3", now, vec![]); paths.insert(format!("t3:demo:p{p}"), format!("C:\\made\\up\\p{p}")); }
    let chat = |live: bool, old: i64| { let at = now - old; (if live { "running" } else { "finished" }, vec![fact("updated", at.into(), now), fact("pinned", false.into(), now), fact("settled", (!live).into(), now), fact("activity", if live { "running" } else { "inactive" }.into(), now), fact("open_requests", 0.into(), now), fact("blocking_requests", 0.into(), now), fact("pending_request", false.into(), now), fact("blocking_request", false.into(), now)]) };
    for i in 0..100 { let (s, f) = chat(i < 12, 600 + i as i64 * 5000); put(format!("chat:demo:c{i}"), &format!("t3:demo:p{}", i % 60), "chat", format!("Chat number {i} about the garden"), s, "shell", now, f) }
    for i in 0..1561 { let (s, f) = chat(i < 24, 900 + i as i64 * 700); put(format!("chat:demo:h{i}"), &format!("chat:demo:c{}", if i < 24 { i % 12 } else { i % 100 }), "helper", format!("Helper {i} for the fence"), s, "shell", now, f) }
    for i in 0..4082 { let kind = if i % 3 == 0 { "chat" } else { "helper" }; let id = |i: usize| format!("{}:s{i}", if i < 2915 { "codex" } else { "claude" }); put(id(i), &if i % 3 == 0 { format!("t3:demo:p{}", i % 60) } else { id(i - i % 3) }, kind, format!("projects 2026-10-{:02} 19:05", 1 + i % 28), "saved", "codex", now, vec![fact("updated", (now - 90_000 - i as i64 * 1500).into(), now)]) }
    for i in 0..15_827usize { let id = format!("change:{i}"); let own = if i % 3 == 0 { format!("chat:demo:c{}", i % 100) } else { format!("chat:demo:h{}", i % 1561) }; paths.insert(id.clone(), format!("C:\\made\\up\\p{}\\src\\part{}\\file-{i}.rs", i % 60, i % 40)); put(id, &own, "change", format!("file-{i}.rs"), "modified", "t3", now - i as i64 * 140, vec![]) }
    for i in 0..3217usize { let id = format!("picture:{i}"); paths.insert(id.clone(), format!("C:\\made\\up\\p{}\\shots\\{i}.png", i % 60)); put(id, &format!("chat:demo:h{}", i % 1561), "picture", format!("shot-{i}.png"), "shown", "t3", now - i as i64 * 400, vec![]) }
    for i in 0..40_934usize { let (id, f) = (format!("report:{i}"), i / 5); paths.insert(id.clone(), format!("C:/made/up/p{}/docs{}/part{}/page-{i}.md", f % 60, f / 60 % 7, f / 420)); put(id, &format!("t3:demo:p{}", f % 60), "report", format!("page-{i}.md"), "indexed", "library", now, vec![]) }
    for i in 0..28 { put(format!("job:{i}"), &format!("chat:demo:c{}", i % 12), "job", format!("Job {i}"), "running", "jobs", now, vec![fact("ram_gb", 1.5.into(), now), fact("why", format!("Made-up reason {i}").into(), now)]) }
    for i in 0..770 { put(format!("find:{i}"), &format!("t3:demo:p{}", i % 60), "find", format!("Find {i}"), "used", "finds", now, vec![fact("home", "rule".into(), now)]) }
    for i in 0..154 { put(format!("program:{i}"), "programs", "program", format!("App {i}"), "installed", "programs", now, vec![]) }
    for i in 0..71 { put(format!("tool:{i}"), "tools", "tool", format!("Tool {i}"), "listed", "registry", now, vec![]) }
    let ok = |record: &str| Source { record: record.into(), time: now, checked: now, ttl: 30, status: "ok", reason: None };
    Map { version: 2, time: now, sources: ["shell", "t3", "jobs", "library"].into_iter().map(|s| (s.to_string(), ok(s))).collect::<BTreeMap<_, _>>(), things: things.into(), links: Default::default(), counts: Default::default(), homes: Default::default(), paths: paths.into(), privacy_digest: None }
}

/// The middle and the slowest of `n` goes, in ms of this thread's own time as the clock saw it.
fn timed<R>(what: &str, n: usize, mut f: impl FnMut() -> R) -> R {
    let mut last = None;
    let mut ms: Vec<f64> = (0..n).map(|_| { let t = Instant::now(); let r = std::hint::black_box(f()); let ms = t.elapsed().as_secs_f64() * 1e3; last = Some(r); ms }).collect();
    ms.sort_by(f64::total_cmp);
    println!("{what:<44} {:>8.2} ms, at best {:>8.2}, slowest {:>8.2}", ms[n / 2], ms[0], ms[n - 1]);
    last.unwrap()
}

/// The same up to the window, without a graphics card.
#[test]
#[ignore = "a measurement, not a check"]
fn cost_of_growing() {
    use crate::load::{Grown, grow_new};
    let now = crate::load::now();
    let mut map = made_up_map(now);
    let mut before = Before::default();
    grow(&map, &mut before);
    crate::load::disk_done();
    grow(&map, &mut before);
    timed("nothing new, so not grown", 25, || matches!(grow_new(&map, &mut before, false), Grown::Same));
    let mut tree = grow(&map, &mut before);
    {
        let mut kept = crate::regrow::Kept::new(crate::load::whole(&map, now, &Default::default()), &map, now);
        let at = map.things.iter().position(|t| t.id == "chat:demo:c5").unwrap();
        let mut n = 0;
        let mut set = |map: &mut Map| { map.things[at + n / 2 % 6].state = if n % 2 == 0 { "waiting on him" } else { "running" }; n += 1 };
        timed("only change the row", 40, || set(&mut map));
        timed("only grow the part, and change the row", 40, || { set(&mut map); kept.next(&map, now).unwrap() });
        kept.next(&map, now).unwrap();
        timed("only dress it", 15, || crate::load::dress(kept.tree().clone(), &map, &kept));
        grow(&map, &mut before);
    }
    timed("copy the tree, and let go of the copy", 15, || tree.clone());
    timed("carry up what's at work", 15, || tree.heat());
    timed("find what's new in all of it", 15, || tree.news(&tree).unwrap().0.len());
    let at = map.things.iter().position(|t| t.id == "chat:demo:c5").unwrap();
    let mut n = 0;
    let few = timed("one chat waits or goes on, all of it", 41, || { map.things[at + n / 2 % 6].state = if n % 2 == 0 { "waiting on him" } else { "running" }; n += 1; match grow_new(&map, &mut before, false) { Grown::Cards(c) => c.len(), Grown::Whole(_) => 99_999, Grown::Same => 0 } });
    println!("{few} cards said something else");
    let was = { let mut t = tree.clone(); for n in &mut t.nodes { n.open = !n.kids.is_empty() && n.usual } t.layout(); t };
    timed("find places for all the cards", 15, || { let mut t = tree.clone(); for n in &mut t.nodes { n.open = !n.kids.is_empty() && n.usual } t.layout_after(&was); t.shown.len() });
}

#[test]
#[ignore = "a measurement, not a check"]
fn cost_of_each_step() {
    let now = crate::load::now();
    let mut map = made_up_map(now);
    println!("{} things", map.things.len());
    let mut before = Before::default();
    grow(&map, &mut before);
    // The disk is asked about every file once, on a thread of its own.
    crate::load::disk_done();
    timed("copy the whole map", 9, || map.clone());
    timed("grow it all from the start", 9, || crate::load::whole(&map, now, &Default::default()));
    timed("grow when nothing changed", 15, || grow(&map, &mut before));
    let mut n = 0;
    timed("grow after one chat started or stopped", 25, || { let t = &mut map.things[69 + 20 + n / 2]; t.state = if n % 2 == 0 { "finished" } else { "running" }; n += 1; grow(&map, &mut before) });
    let tree = grow(&map, &mut before);
    let kinds = |w: crate::tree::What| tree.nodes.iter().filter(|n| n.what == w).count();
    println!("{} nodes, {} folders, {} lists", tree.nodes.len(), kinds(What::Folder), kinds(What::List));
    timed("copy the tree, and let go of the copy", 15, || tree.clone());
    let mut counted = tree.clone();
    timed("carry up what's at work", 15, || counted.heat());
    timed("one number for what it shows", 15, || crate::window::same(&tree));
    timed("make the search list", 15, || Finder::new(&tree));
    let card = crate::gpu::Card::open();
    let mut a = App::new(Gpu::new(&card.device, &card.queue, (2316, 1400)), tree, Finder::default(), Default::default(), Arc::new(|| {}));
    println!("{} cards shown", a.tree.shown.len());
    a.tick();
    timed("draw the whole map again", 15, || { a.changed += 1; a.tick(); a.draw() });
    let trusted = trust(&map);
    let mut trees: Vec<_> = (0..15).map(|i| { map.things[69 + 20 + i].state = if i % 2 == 0 { "finished" } else { "running" }; let t = grow(&map, &mut before); let f = Finder::new(&t); (t, f) }).collect();
    timed("take in a new tree", 15, || { let (t, f) = trees.pop().unwrap(); a.arrive(t, f, trusted.clone()) });
    timed("the small map at the corner", 15, || a.mini_picture());
    timed("the list at the side", 15, || a.side());
}
