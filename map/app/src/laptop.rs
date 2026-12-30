//! Optional, local-only metadata from the read-only T3 link. No remote status or message bodies.
use crate::tree::{Kind, Tree, What, key};
use crate::load::{ago, plain};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

#[derive(Deserialize, Default)]
struct Snapshot { time: i64, environment: String, projects: Vec<Project>, threads: Vec<Chat> }
#[derive(Deserialize)]
struct Project { id: String, title: String }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chat {
    thread_id: String, project_id: String, parent_thread_id: Option<String>,
    title: String, updated_at: String, archived: bool,
}

/// The list as it was last read, and what it was read from: its date and size, and the privacy settings.
type Last = (Option<(std::time::SystemTime, u64, String)>, Option<std::sync::Arc<Snapshot>>);

/// It's read again when the file or the privacy settings are other than the last time. If either can't be told, it's read.
fn read() -> Option<std::sync::Arc<Snapshot>> {
    static LAST: std::sync::Mutex<Last> = std::sync::Mutex::new((None, None));
    let of = || {
        let file = std::fs::metadata(crate::save::folder().join("laptop.json")).ok()?;
        Some((file.modified().ok()?, file.len(), collect::privacy()?))
    };
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let now = of();
    if now.is_some() && last.0 == now { return last.1.clone() }
    let data = read_all().map(std::sync::Arc::new);
    // Either one can change while it's being read.
    let sure = data.is_some() && of() == now;
    *last = (now.filter(|_| sure), data.clone());
    data
}

fn read_all() -> Option<Snapshot> {
    let p = crate::save::folder().join("laptop.json");
    if std::fs::metadata(&p).ok()?.len() > 8 << 20 { return None }
    let mut data: Snapshot = serde_json::from_slice(&std::fs::read(p).ok()?).ok()?;
    let policy = collect::private_topics()?;
    let mut private = HashSet::new();
    for t in &data.threads {
        if t.title == "Private chat" || policy(&t.title) { private.insert(t.thread_id.clone()); }
    }
    loop {
        let old = private.len();
        for t in &data.threads {
            if t.parent_thread_id.as_ref().is_some_and(|id| private.contains(id)) {
                private.insert(t.thread_id.clone());
            }
        }
        if old == private.len() { break }
    }
    for t in &mut data.threads {
        if private.contains(&t.thread_id) { t.title = "Private chat".into() }
    }
    Some(data)
}

/// The cards that were on the map already and say what the laptop's list says now.
pub fn attach(tree: &mut Tree, now: i64) -> HashSet<u32> {
    let (Some(area), had) = (tree.find(key("laptop")), tree.nodes.len() as u32) else { return HashSet::new() };
    // A new rule must hide a chat and its helpers before the next tree reaches search or disk.
    let Some(snapshot) = read() else { return HashSet::new() };
    add(tree, area, &snapshot, now);
    snapshot.threads.iter().filter_map(|t| tree.find(key(&format!("chat:{}:{}", snapshot.environment, t.thread_id)))).chain([area]).filter(|i| *i < had).collect()
}

fn add(tree: &mut Tree, area: u32, data: &Snapshot, now: i64) {
    let env = &data.environment;
    if env.is_empty() || data.time <= 0 || data.threads.is_empty() { return }
    let Some(read_at) = chrono::DateTime::from_timestamp(data.time, 0) else { return };
    let mut projects = HashMap::new();
    for p in &data.projects {
        if projects.contains_key(&p.id) { continue }
        let i = tree.add(area, &format!("laptop:{env}:{}", p.id), What::Project, Kind::Project, plain(&p.title), 180.);
        tree.nodes[i as usize].usual = true;
        projects.insert(&p.id, i);
    }
    let id = |thread: &str| format!("chat:{env}:{thread}");
    let mut pending: Vec<_> = data.threads.iter().collect();
    let mut seen = HashSet::new();
    let mut roots = false;
    while !pending.is_empty() {
        let old = pending.len();
        pending.retain(|t| {
            let address = id(&t.thread_id);
            let existing = tree.find(key(&address));
            let parent = t.parent_thread_id.as_deref().and_then(|s| tree.find(key(&id(s))));
            if !roots && existing.is_none() && t.parent_thread_id.is_some() && parent.is_none() { return true }
            if !seen.insert(&t.thread_id) { return false }
            let i = existing.unwrap_or_else(|| {
                let par = parent.or_else(|| projects.get(&t.project_id).copied()).unwrap_or(area);
                let what = if parent.is_some() { What::Helper } else { What::Chat };
                tree.add(par, &address, what, Kind::Chat, plain(&t.title), 180.)
            });
            let n = &mut tree.nodes[i as usize];
            n.state = crate::tree::State::Quiet;
            n.since = 0;
            n.hidden |= t.title == "Private chat";
            n.name = if n.hidden { "Private chat".into() } else { plain(&t.title) };
            n.say = if t.archived { "Archived on laptop" } else { "Laptop snapshot" }.into();
            n.time = chrono::DateTime::parse_from_rfc3339(&t.updated_at).map_or(0, |d| d.timestamp());
            n.when = ago(n.time, now);
            false
        });
        // Missing or cyclic parents stay on the named project.
        roots = old == pending.len();
    }
    tree.nodes[area as usize].time = data.time;
    tree.nodes[area as usize].usual = true;
    tree.nodes[area as usize].say = format!("{} chats, read {}", seen.len(), read_at.with_timezone(&chrono::Local).format("%d %b %H:%M"));
}

#[test]
fn snapshot_deduplicates_cross_machine_links_and_keeps_archived_children() {
    let mut t = Tree::default();
    let pc = t.add(crate::tree::NONE, "pc", What::Pc, Kind::Pc, "PC".into(), 0.);
    let area = t.add(pc, "laptop", What::Area, Kind::Area, "Laptop".into(), 0.);
    let root = t.add(pc, "chat:sample:r", What::Far, Kind::Chat, "Remote".into(), 0.);
    let chat = |id: &str, parent: Option<String>| Chat {
        thread_id: id.into(), project_id: "p".into(), parent_thread_id: parent,
        title: id.into(), updated_at: "2026-12-28T14:35:00Z".into(), archived: id == "a",
    };
    let data = Snapshot { time: 1798502164, environment: "sample".into(),
        projects: vec![Project { id: "p".into(), title: "Sample".into() }],
        threads: vec![chat("a", Some("r".into())), chat("r", None), chat("r", None), chat("x", Some("absent".into()))] };
    add(&mut t, area, &data, data.time);
    assert_eq!(t.nodes.iter().filter(|n| n.id.starts_with("chat:")).count(), 3);
    assert_eq!(t.nodes[t.find(key("chat:sample:a")).unwrap() as usize].par, root);
    assert!(t.nodes[area as usize].say.starts_with("3 chats, read "));
    assert!(t.nodes.iter().all(|n| n.state == crate::tree::State::Quiet));
}

impl crate::app::App {
    pub fn machine(&mut self, laptop: bool) {
        if self.steer.laptop == laptop { return }
        self.leave();
        self.steer.happening = false;
        self.steer.menu = None;
        self.steer.peek = None;
        self.mark_pick(None);
        self.switch_root(laptop);
        self.everywhere();
    }

    pub fn switch_root(&mut self, laptop: bool) {
        if self.steer.laptop == laptop { return }
        self.steer.laptop = laptop;
        self.reproject();
    }
}

pub fn age(t: &Tree, now: i64) -> String {
    let Some(n) = t.find(key("laptop")).map(|i| &t.nodes[i as usize]) else { return "No laptop copy".into() };
    if n.time <= 0 {
        return if n.kids.is_empty() { "No laptop copy".into() } else { "Laptop copy · age unknown".into() }
    }
    match now.saturating_sub(n.time) {
        ..0 => "Laptop copy · check the date".into(),
        0..60 => "Laptop copy · less than a minute old".into(),
        s @ 60..3600 => format!("Laptop copy · {} min old", s / 60),
        s @ 3600..86400 => format!("Laptop copy · {} h old", s / 3600),
        s => format!("Laptop copy · {} d old", s / 86400),
    }
}

#[test]
fn the_copy_is_dated_even_after_selection_and_a_refresh() {
    use crate::tree::NONE;
    let mut t = Tree::default();
    t.add(NONE, "pc", What::Pc, Kind::Pc, "This PC".into(), 0.);
    let area = t.add(0, "laptop", What::Area, Kind::Area, "Laptop".into(), 0.);
    assert_eq!(age(&t, 100), "No laptop copy");
    let data = Snapshot { time: 100, environment: "demo".into(), projects: vec![Project { id:"p".into(), title:"Shed".into() }], threads: vec![Chat {
        thread_id:"one".into(), project_id:"p".into(), parent_thread_id:None, title:"Plans".into(), updated_at:String::new(), archived:false,
    }] };
    add(&mut t, area, &data, 100);
    assert_eq!(age(&t, 820), "Laptop copy · 12 min old");
    assert_eq!(age(&t, 3700), "Laptop copy · 1 h old");
    assert_eq!(t.nodes[3].state, crate::tree::State::Quiet);
    assert!(t.on_laptop(3));
    assert!(!t.on_laptop(0));
}
