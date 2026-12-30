//! Keeps the last tree and grows only the chats that did something since. Whatever isn't certain to come out the same as
//! growing it all is left to `load::whole`, which also runs every ten minutes. The test here holds the two against each other.

use crate::load::{Grow, ago, disk_news, is_work, last, say, stands, state, text};
use crate::tree::{Kind, State, Tree, What, key};
use collect::{Fact, Map, Thing, Things, says_the_same};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// All of it is grown again this often, because that also asks the disk again which files are still there.
const ALL: i64 = 600;
/// Times such as "14 min", and what has stood long enough, are looked at this often.
const LOOK: i64 = 20;

pub struct Kept {
    /// The tree before anything is laid over it or counted.
    raw: Tree,
    things: Things,
    paths: collect::Paths,
    t3_read: bool,
    rows: HashMap<u64, Arc<Thing>>,
    kids: HashMap<u64, HashSet<u64>>,
    projects: HashSet<u64>,
    /// Whether each chat and job stood when it was last looked at, and how it was.
    stood: HashMap<u64, (bool, State)>,
    grown: i64,
    pub looked: i64,
    pub disk: u64,
    /// How many times something that's drawn came out different.
    pub news: u64,
    /// How many times a card came, went, or moved to another place in the tree.
    pub moves: u64,
    /// The cards that may say something else since `moves` last changed or this was last emptied.
    pub touched: Vec<u32>,
}

/// Why all of it has to be grown.
pub(crate) type Whole = &'static str;

fn t3_read(map: &Map) -> bool { map.sources.get("t3").is_some_and(|s| s.status == "ok") }
fn is_project(t: &Thing) -> bool { matches!(t.kind, "project" | "catalog_project") }
/// A card that comes from a chat or a job, or the list that holds the rest of them.
fn is_chats(t: &Tree, i: u32) -> bool {
    let n = &t.nodes[i as usize];
    matches!(n.what, What::Chat | What::Helper | What::Session | What::Far | What::Job) || n.what == What::List && (n.id.starts_with("list:chats:") || n.id.starts_with("list:small:"))
}

/// Whether something here was called by its name in `was`, and isn't any more.
pub(crate) fn hidden_since(was: &Things, is: &Things) -> bool {
    is.since_then(was).into_iter().any(|(was, is)| was.zip(is).is_some_and(|(a, b)| a.name != b.name && b.name.starts_with("Private ")))
}

impl Kept {
    pub fn new(raw: Tree, map: &Map, now: i64) -> Kept {
        let mut k = Kept { raw, things: map.things.clone(), paths: map.paths.clone(), t3_read: t3_read(map), rows: HashMap::with_capacity(map.things.len()), kids: HashMap::new(), projects: HashSet::new(), stood: HashMap::new(), grown: now, looked: now, disk: disk_news(), news: 1, moves: 1, touched: vec![] };
        for t in map.things.shares() { k.add(t, now) }
        k
    }
    pub fn tree(&self) -> &Tree { &self.raw }
    /// Where each card was.
    pub fn order(self) -> HashMap<u64, u32> { self.raw.at }
    /// Whether a name this tree still shows has been hidden since.
    pub fn hides(&self, map: &Map) -> bool { hidden_since(&self.things, &map.things) }
    /// A chat that stood and still does, and says the same as before except when it last did something.
    fn draws_the_same(&self, a: &Thing, b: &Thing, now: i64) -> bool {
        let shown = |f: &&Fact| !matches!(f.key.as_str(), "updated" | "activity");
        (&a.id, a.kind, a.state, &a.name, &a.parent) == (&b.id, b.kind, b.state, &b.name, &b.parent)
            && a.facts.iter().filter(shown).map(|f| (&f.key, &f.value)).eq(b.facts.iter().filter(shown).map(|f| (&f.key, &f.value)))
            && self.stood.get(&key(&a.id)) == Some(&(true, state(b, now))) && stands(b, now) && last(a) > 0 && last(b) > 0
    }
    pub fn project(&self, k: u64) -> Option<&Thing> { self.projects.contains(&k).then(|| self.rows.get(&k)).flatten().map(|t| &**t) }
    fn projects(&self) -> impl Iterator<Item = &Thing> { self.projects.iter().filter_map(|k| self.rows.get(k)).map(|t| &**t) }

    fn add(&mut self, t: &Arc<Thing>, now: i64) {
        let k = key(&t.id);
        if let Some(p) = &t.parent { self.kids.entry(key(p)).or_default().insert(k); }
        if is_project(t) { self.projects.insert(k); }
        if is_work(t) { self.stood.insert(k, (stands(t, now), state(t, now))); }
        self.rows.insert(k, t.clone());
    }
    fn drop(&mut self, t: &Thing) {
        let k = key(&t.id);
        if let Some(v) = t.parent.as_ref().and_then(|p| self.kids.get_mut(&key(p))) { v.remove(&k); }
        self.projects.remove(&k);
        self.stood.remove(&k);
        self.rows.remove(&k);
    }

    /// The tree for this map, or why it has to be grown from the start.
    pub fn next(&mut self, map: &Map, now: i64) -> Result<(), Whole> {
        if now - self.grown >= ALL || now < self.looked { return Err("it's time") }
        if disk_news() != self.disk { return Err("files came or went") }
        if t3_read(map) != self.t3_read { return Err("T3's records came or went") }
        let mut news: HashSet<u64> = HashSet::new();
        for (was, is) in map.things.since_then(&self.things) {
            let any = is.as_ref().or(was.as_ref()).unwrap();
            let same = was.as_ref().zip(is.as_ref()).is_some_and(|(a, b)| says_the_same(a, b));
            let work = |t: &Option<Arc<Thing>>| t.as_ref().is_none_or(|t| is_work(t));
            if !same && let Some((a, b)) = was.as_ref().zip(is.as_ref()) && is_work(a) && self.draws_the_same(a, b, now) && let Some(i) = self.raw.find(key(&b.id)) {
                let (time, n) = (last(b), &mut self.raw.nodes[i as usize]);
                let when = ago(time, now);
                if n.time > 0 { n.time = time; self.touched.push(i); if n.when != when { n.when = when; self.news += 1 } }
                self.drop(a);
                self.add(b, now);
                continue
            }
            if same || matches!(any.kind, "pc" | "booking") && was.is_some() == is.is_some() || any.kind == "booking" {
                if any.kind == "pc" && was.as_ref().zip(is.as_ref()).is_some_and(|(a, b)| a.name != b.name) { return Err("the PC's name") }
            } else if work(&was) && work(&is) || matches!(any.kind, "change" | "picture") {
                for t in [&was, &is].into_iter().flatten() {
                    if is_work(t) { news.insert(key(&t.id)); }
                    if let Some(p) = &t.parent { news.insert(key(p)); }
                }
            } else {
                let project = |a: &Thing, b: &Thing| is_project(a) && a.kind == b.kind && a.name == b.name && a.parent == b.parent && (a.state == "paused") == (b.state == "paused")
                    && text(a, "folder") == text(b, "folder") && say(a, What::Project, now, true) == say(b, What::Project, now, true);
                if !was.as_ref().zip(is.as_ref()).is_some_and(|(a, b)| project(a, b)) { return Err("something other than a chat") }
                // Its last commit dates it.
                self.touched.extend(self.raw.find(key(&any.id)));
                self.news += (was.as_ref().and_then(|t| t.fact("head")).map(|f| &f.value) != is.as_ref().and_then(|t| t.fact("head")).map(|f| &f.value)) as u64;
            }
            if let Some(t) = &was { self.drop(t) }
            if let Some(t) = &is {
                self.add(t, now);
                // Read again, and dated by that.
                if same && let Some(i) = self.raw.find(key(&t.id)) && self.raw.nodes[i as usize].time > 0 { self.raw.nodes[i as usize].time = last(t); self.touched.push(i) }
            }
        }
        let (gone, new) = (self.paths.without(&map.paths), map.paths.without(&self.paths));
        if !gone.is_empty() || !new.is_empty() {
            let moved = gone.iter().any(|(k, v)| map.paths.get(k) != Some(v) && (k.starts_with("logo:") || self.rows.contains_key(&key(k))));
            if moved || new.iter().any(|(k, _)| k.starts_with("logo:") && !self.paths.contains_key(k)) { return Err("something moved") }
            self.paths = map.paths.clone();
        }
        self.things = map.things.clone();
        if now - self.looked >= LOOK {
            self.looked = now;
            for (k, was) in &mut self.stood {
                let Some(t) = self.rows.get(k) else { continue };
                let is = (stands(t, now), state(t, now));
                if *was != is { *was = is; news.insert(*k); }
            }
            for n in &mut self.raw.nodes { if n.time > 0 { let w = ago(n.time, now); if w != n.when { n.when = w; self.news += 1 } } }
        }
        // Whatever a chat hangs from says something about it too, up to its project.
        let mut tops = HashSet::new();
        for k in news.clone() {
            let mut at = k;
            // One that's gone has a parent that's in the list by itself.
            while let Some(t) = self.rows.get(&at) {
                if !is_work(t) { tops.insert(at); break }
                news.insert(at);
                at = key(t.parent.as_deref().ok_or("no parent")?);
            }
        }
        self.news += !tops.is_empty() as u64;
        for top in tops { self.regrow(top, &news, map, now)? }
        Ok(())
    }

    /// The chats and jobs of one project, folder, or area.
    fn regrow(&mut self, top: u64, news: &HashSet<u64>, map: &Map, now: i64) -> Result<(), Whole> {
        let t = self.rows.get(&top).ok_or("no such place")?;
        // A project's own folder has no card. What's in it is the project's.
        let p = match self.raw.find(top) {
            Some(p) => p,
            None => {
                let mut of = self.projects().filter(|p| text(p, "folder") == Some(t.id.as_str())).filter_map(|p| self.raw.find(key(&p.id))).filter(|i| self.raw.nodes[*i as usize].full == Kind::Project);
                let p = of.next().ok_or("a place with no card")?;
                if of.next().is_some() { return Err("a folder two projects share") }
                p
            }
        };
        let place = &self.raw.nodes[p as usize];
        if !matches!(place.what, What::Project | What::Folder | What::Area) { return Err("chats somewhere new") }
        let whole = place.full == Kind::Project;
        let owner = self.rows.get(&place.key).ok_or("a card with no row")?;
        let empty = HashSet::new();
        let kids = |k: u64| self.kids.get(&k).unwrap_or(&empty).iter().filter_map(|k| self.rows.get(k)).map(|t| &**t);
        let mut mine: Vec<&Thing> = kids(place.key).filter(|t| is_work(t)).collect();
        if whole && let Some(f) = text(owner, "folder").filter(|f| f.starts_with("root:")) { mine.extend(kids(key(f)).filter(|t| is_work(t))) }

        let mut g = Grow { tree: Tree::default(), map, kids: HashMap::new(), now, was: &self.raw.at, front: HashSet::new(), open: HashSet::new(), keep: Some((&self.raw, news)) };
        let mut row = mine.clone();
        while let Some(t) = row.pop() {
            let all: Vec<&Thing> = kids(key(&t.id)).collect();
            row.extend(all.iter().filter(|t| is_work(t)));
            if !all.is_empty() { g.kids.insert(&t.id, all); }
            if !stands(t, now) { continue }
            let mut at = Some(t);
            while let Some(t) = at.filter(|t| is_work(t)) {
                if !g.front.insert(&t.id) { break }
                at = t.parent.as_deref().and_then(|p| self.rows.get(&key(p))).map(|t| &**t);
            }
        }
        let live = mine.iter().any(|t| g.front.contains(t.id.as_str()));
        let mut area = p;
        while !matches!(self.raw.nodes[area as usize].what, What::Area | What::Pc) { area = self.raw.nodes[area as usize].par }
        let area = self.raw.nodes[area as usize].id.clone();
        // A project that wakes up or goes quiet changes places, and maybe the colours of others.
        if whole && area.as_ref() == "projects" && live != (self.raw.nodes[place.par as usize].what == What::Area) { return Err("a project woke up or went quiet") }

        let hue = place.hue;
        let mut root = place.clone();
        root.kids.clear();
        g.tree.nodes.push(root);
        let (jobs, chats): (Vec<_>, Vec<_>) = mine.into_iter().partition(|t| t.kind == "job");
        g.chats(0, chats, hue, false);
        g.jobs(0, jobs, hue);
        let new = g.tree;

        let old = &place.kids;
        let first = old.iter().position(|i| is_chats(&self.raw, *i));
        // Only an area's projects come before its chats.
        let start = first.or_else(|| old.iter().position(|i| { let n = &self.raw.nodes[*i as usize]; n.full != Kind::Project && !n.id.starts_with("list:quiet:") })).unwrap_or(old.len());
        let stop = start + old[start..].iter().take_while(|i| is_chats(&self.raw, **i)).count();
        if old[stop..].iter().any(|i| is_chats(&self.raw, *i)) { return Err("chats in two places") }
        let from = old.get(start).copied().unwrap_or_else(|| self.raw.end(p));
        let to = if stop > start { self.raw.end(old[stop - 1]) } else { from };
        if whole { self.raw.nodes[p as usize].usual = live && area.as_ref() != "life" }
        let keys = |n: &[crate::tree::Node]| n.iter().map(|n| n.key).collect::<Vec<_>>();
        self.moves += (keys(&self.raw.nodes[from as usize..to as usize]) != keys(&new.nodes[1..])) as u64;
        self.touched.push(p);
        self.touched.extend(from..to);
        self.raw.splice(p, (from, to), start..stop, new);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load::whole;
    use collect::Source;

    /// Numbers that come out the same in every run.
    struct Dice(u64);
    impl Dice {
        fn roll(&mut self, n: usize) -> usize { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; (self.0 >> 20) as usize % n }
        fn one<'a>(&mut self, of: &[&'a str]) -> &'a str { of[self.roll(of.len())] }
    }
    fn fact(k: &str, v: impl Into<serde_json::Value>) -> Fact { Fact { key: k.into(), value: v.into(), source: "t3".into(), time: 0, reason: None } }
    fn row(id: String, parent: &str, kind: &'static str, state: &'static str, time: i64) -> Thing {
        Thing { name: format!("Made-up {id}"), id, parent: Some(parent.into()), kind, state, proof: "sample", source: "t3".into(), time, facts: vec![] }
    }
    fn chat(d: &mut Dice, i: usize, parent: &str, now: i64) -> Thing {
        let kind = if parent.starts_with("chat:") { "helper" } else { "chat" };
        let states = ["finished", "finished", "finished", "idle", "running", "waiting", "failed", "interrupted", "waiting on him"];
        let mut t = row(format!("chat:pc:{i}"), parent, kind, states[d.roll(states.len())], now);
        t.facts = vec![fact("updated", now - [30, 600, 5000, 50_000, 200_000][d.roll(5)]), fact("settled", d.roll(2) == 0), fact("pinned", d.roll(9) == 0), fact("asked_you", d.roll(12) == 0)];
        t
    }
    fn job(d: &mut Dice, i: usize, parent: &str, now: i64) -> Thing {
        let mut t = row(format!("job:{i}"), parent, "job", ["running", "waiting", "paused"][d.roll(3)], now);
        t.facts.push(fact("ram_gb", [0.1, 0.1, 3.5][d.roll(3)]));
        if d.roll(3) == 0 { t.facts.push(fact("why", "Made-up reason")) }
        t
    }
    fn first(d: &mut Dice, now: i64, chats: usize) -> Vec<Thing> {
        let mut v = vec![Thing { parent: None, ..row("pc".into(), "", "pc", "snapshot", now) }];
        for a in ["projects", "life", "archives", "tools", "notes", "programs", "laptop", "unlinked"] { v.push(row(a.into(), "pc", if a == "unlinked" { "group" } else { "area" }, "area", now)) }
        for p in 0..8 {
            v.push(row(format!("root:{p}"), "projects", "folder", "indexed", now));
            let mut t = row(format!("project:{p}"), if p == 7 { "life" } else { "projects" }, if p % 3 == 0 { "catalog_project" } else { "project" }, "unknown", now);
            if p % 2 == 0 { t.facts.push(fact("folder", format!("root:{p}"))) }
            if p == 6 { t.name = "_Kept on top".into() }
            v.push(t);
            for r in 0..p { v.push(row(format!("report:{p}-{r}"), &format!("project:{p}"), "report", "indexed", now)) }
        }
        for i in 0..chats {
            let parent = match d.roll(8) { 0 => "unlinked".into(), 1 => format!("root:{}", d.roll(4)), 2 | 3 if i > 20 => format!("chat:pc:{}", d.roll(i)), _ => format!("project:{}", d.roll(8)) };
            let t = chat(d, i, &parent, now);
            for f in 0..d.roll(5) { v.push(row(format!("change:{i}-{f}"), &t.id, d.one(&["change", "change", "picture"]).to_owned().leak(), "changed", now - f as i64)) }
            v.push(t);
        }
        for i in 0..chats / 12 { let p = parent(d, &v); v.push(job(d, i, &p, now)) }
        v
    }
    /// Somewhere that's on the map.
    fn parent(d: &mut Dice, rows: &[Thing]) -> String {
        let p = match d.roll(4) { 0 => "unlinked".into(), 1 => format!("project:{}", d.roll(8)), 2 => format!("root:{}", d.roll(8)), _ => format!("chat:pc:{}", d.roll(150)) };
        if rows.iter().any(|t| t.id == p) { p } else { "unlinked".into() }
    }
    fn map(things: Vec<Thing>, time: i64) -> Map {
        let ok = |time| Source { record: "made up".into(), time, checked: time, ttl: 30, status: "ok", reason: None };
        Map { version: 2, time, sources: ["shell", "t3"].into_iter().map(|s| (s.to_string(), ok(time))).collect(), things: things.into(), links: Default::default(), counts: Default::default(), homes: Default::default(), paths: Default::default(), privacy_digest: None }
    }
    fn says(t: &Tree) -> Vec<String> {
        t.nodes.iter().enumerate().map(|(i, n)| {
            assert_eq!(t.find(n.key), Some(i as u32), "{} is found where it is", n.id);
            format!("{i} {} {:?} {:?} {:?} | {} | {} | {} | {:?} {} {} {} {} {} {} | in {} at {} with {:?} usual {} hot {:?} over {} {} path {:?}", n.id, n.what, n.kind, n.full, n.name, n.say, n.when, n.state, n.time, n.since, n.hidden, n.stopped, n.gone, n.hue, n.par as i64, n.depth, n.kids, n.usual, n.hot, n.inside, n.chats, n.path)
        }).collect()
    }

    /// The same without the time each last did something, which isn't drawn.
    fn looks(says: &[String]) -> Vec<String> {
        says.iter().map(|s| { let (a, b) = s.split_once(" | ").unwrap(); let mut p: Vec<&str> = b.split(" | ").collect(); let (end, l) = (p.pop().unwrap(), p.pop().unwrap()); let mut l: Vec<&str> = l.split(' ').collect(); l.remove(1); format!("{a} | {} | {} | {end}", p.join(" | "), l.join(" ")) }).collect()
    }

    /// One thing happens to a chat or a job.
    fn stir(d: &mut Dice, rows: &mut Vec<Thing>, new: &mut usize, now: i64, round: usize) {
        let works: Vec<usize> = (0..rows.len()).filter(|i| rows[*i].id.starts_with("chat:")).collect();
        let i = works[d.roll(works.len())];
        match d.roll(11) {
            9 | 10 => { let t = rows[i].facts.iter_mut().find(|f| f.key == "updated"); if let Some(f) = t { f.value = (now - [0, 20, 3000][d.roll(3)]).into() } }
            0..=3 => { let (id, p) = (rows[i].id.clone(), rows[i].parent.clone()); rows[i] = Thing { id, parent: p.clone(), ..chat(d, 0, &p.unwrap(), now) } }
            4 => { let p = parent(d, rows); let at = d.roll(rows.len() - 20) + 20; rows.insert(at, chat(d, *new, &p, now)); *new += 1 }
            5 => { let p = parent(d, rows); rows.push(job(d, *new, &p, now)); *new += 1 }
            6 => { if let Some(j) = rows.iter().position(|t| t.kind == "job") { rows.remove(j); } }
            7 => { let id = rows[i].id.clone(); rows.push(row(format!("change:n{new}"), &id, if d.roll(2) == 0 { "picture" } else { "change" }, "added", now)); *new += 1 }
            _ => { rows[i].name = if d.roll(2) == 0 { "Private chat".into() } else { format!("Another name {round}") } }
        }
    }

    /// The window's own tree gets single cards where it can. It has to look like the whole tree every time, a hidden name
    /// has to come as a whole tree, and a map that's said to be nothing new has to look like the last.
    #[test]
    fn cards_sent_by_themselves_give_the_same_tree() {
        use crate::load::{Before, Grown, grow, grow_new};
        let (mut some, mut wholes, mut same) = (0, 0, 0);
        for seed in 1..=8u64 {
            let d = &mut Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let mut now = 1_800_000_000;
            let mut rows = first(d, now, if seed % 2 == 0 { 150 } else { 14 });
            let (mut new, mut m) = (150, map(rows.clone(), now));
            let mut before = Before::default();
            let mut shown = grow(&m, &mut before);
            let mut finder = crate::find::Finder::new(&shown);
            for round in 0..200 {
                now += [0, 0, 5, LOOK, 45][d.roll(5)];
                for _ in 0..d.roll(3) { stir(d, &mut rows, &mut new, now, round) }
                let mut next = map(rows.clone(), now);
                next.things = Things::since(rows.clone(), &m.things);
                let hides = before.hides(&next);
                let private = |m: &Map| m.things.iter().filter(|t| t.name == "Private chat").map(|t| t.id.clone()).collect::<HashSet<_>>();
                let (was, is) = (private(&m), private(&next));
                let old: HashSet<String> = m.things.iter().map(|t| t.id.clone()).collect();
                assert_eq!(hides, is.iter().any(|i| !was.contains(i) && old.contains(i)), "seed {seed}, round {round}");
                m = next;
                let got = grow_new(&m, &mut before, false);
                // The same map from the start, with the ages of projects as they were: those are counted every 20 s, as a chat's are.
                let is = |shown: &Tree| {
                    let kept = before.kept();
                    let mut t = crate::load::dress(kept.tree().clone(), &m, kept);
                    assert!(t.nodes.iter().all(|n| n.kids.is_sorted()));
                    for (n, o) in t.nodes.iter_mut().zip(&shown.nodes).filter(|(n, o)| n.what == What::Project && n.when != o.when) { assert!(n.time - o.time < 2 * LOOK || n.time == o.time); n.when = o.when.clone() }
                    says(&t)
                };
                match got {
                    Grown::Same => { same += 1; assert!(!hides); assert_eq!(looks(&is(&shown)), looks(&says(&shown)), "seed {seed}, round {round}") }
                    Grown::Cards(cards) => {
                        assert!(!hides);
                        some += 1;
                        for c in cards { let i = c.i; c.put(&mut shown.nodes[i as usize]); finder.hear(&shown, i) }
                        let (a, b) = (is(&shown), says(&shown));
                        if let Some(i) = (0..a.len()).find(|i| a[*i] != b[*i]) { panic!("seed {seed}, round {round}\n all of it {:?}\n by card   {:?}", a[i], b[i]) }
                        for q in ["made", "another name", "job", "private"] { assert_eq!(finder.find(q), crate::find::Finder::new(&shown).find(q), "{q}") }
                    }
                    Grown::Whole(t) => { wholes += 1; shown = t; assert_eq!(is(&shown), says(&shown)); finder = crate::find::Finder::new(&shown); finder.find("made"); }
                }
            }
        }
        println!("{some} times some cards, {wholes} whole, {same} with nothing to show");
        assert!(some > 100 && wholes > 100 && same > 100);
    }

    /// Two hundred rounds of made-up news. Growing the part that changed has to give the very tree that growing it all does.
    #[test]
    fn a_part_grown_again_is_the_same_as_all_of_it() {
        let (mut parts, mut changed, mut still, mut wholes) = (0, 0, 0, HashMap::<Whole, usize>::new());
        for seed in 1..=12u64 {
            let d = &mut Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let mut now = 1_800_000_000;
            // Every other map has so few chats that whole projects are quiet.
            let mut rows = first(d, now, if seed % 2 == 0 { 150 } else { 14 });
            let mut new = 150;
            let mut m = map(rows.clone(), now);
            let mut kept = Kept::new(whole(&m, now, &HashMap::new()), &m, now);
            for round in 0..200 {
                now += [0, 0, LOOK, 45, 1000][d.roll(5)];
                for _ in 0..d.roll(4) { stir(d, &mut rows, &mut new, now, round) }
                // Rows that say the same are shared with the map before, as the reader does.
                let mut next = map(rows.clone(), now);
                next.things = Things::since(rows.clone(), &m.things);
                m = next;
                let (was, before, news) = (kept.raw.at.clone(), says(&kept.raw), kept.news);
                let all = whole(&m, now, &was);
                match kept.next(&m, now) {
                    Ok(()) => {
                        parts += 1;
                        let (a, b) = (says(&kept.raw), says(&all));
                        changed += (a != before) as usize;
                        // Nothing new means nothing on the map looks different. Only when a chat last did something may be.
                        if kept.news == news { still += 1; assert_eq!(looks(&a), looks(&before), "seed {seed}, round {round}") }
                        if let Some(i) = (0..a.len().max(b.len())).find(|i| a.get(*i) != b.get(*i)) { panic!("seed {seed}, round {round}, card {i}\n in part {:?}\n all of it {:?}", a.get(i), b.get(i)) }
                    }
                    Err(why) => { *wholes.entry(why).or_default() += 1; kept = Kept::new(all, &m, now) }
                }
            }
        }
        println!("{parts} grown in part, {changed} of them to something new, {still} with nothing new to draw. All of it: {wholes:?}");
        assert!(changed > 800 && still > 50 && wholes.contains_key("a project woke up or went quiet"), "{changed} changed in part, {wholes:?}");
    }
}
