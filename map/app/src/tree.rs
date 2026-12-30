//! The family tree, and where everything goes. What's in it comes from `load.rs`. The layout is a port of `rows()`,
//! `measure()`, and `put()` from version three of the drawing (`tree-v3-layout.js`), with its sizes and gaps.

use crate::Rect;
use std::collections::HashMap;
use std::sync::Arc;

pub const NONE: u32 = u32::MAX;

/// How a card looks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind { Pc, Area, Project, Folder, Chat, File, More, Mini }

/// What it is, which decides what can be done with it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum What { Pc, Area, Project, Folder, Chat, Helper, Session, Far, Job, File, Page, Picture, Find, Tool, App, Other, List }

impl What {
    /// Whether it can be at work: a chat, a helper, or a job.
    pub fn works(self) -> bool { matches!(self, What::Chat | What::Helper | What::Session | What::Job) }
    /// What to call it while its name can't be shown: the same words the reader uses, so they stay the same after a restart.
    pub fn private(self) -> &'static str {
        match self { What::Chat | What::Helper | What::Far | What::Session => "Private chat", What::Job => "Private job", _ => self.word() }
    }
    /// What to call it in the search list.
    pub fn word(self) -> &'static str {
        match self { What::Pc => "PC", What::Area => "Area", What::Project => "Project", What::Folder => "Folder", What::Chat | What::Session => "Chat", What::Helper | What::Far => "Helper", What::Job => "Job", What::File => "File", What::Page => "Page", What::Picture => "Picture", What::Find => "Find", What::Tool => "Tool", What::App => "App", What::Other | What::List => "" }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub enum State { Quiet, Working, Asked, Failed, Waiting, Missed }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fan { None, Row, Hang, Grid }

/// What a card says. Copies of a tree share it, so a copy is cheap.
#[derive(Clone)]
pub struct Words {
    pub id: Arc<str>,
    pub name: String,
    pub say: String,
    pub when: String,
    /// Where it is on this PC. A second line is where to look if the first is gone.
    pub path: Option<Arc<str>>,
    /// The project's own logo.
    pub logo: Option<Arc<str>>,
    pub link: Option<Arc<crate::project_links::Link>>,
}
impl std::ops::Deref for Node { type Target = Words; fn deref(&self) -> &Words { &self.words } }
impl std::ops::DerefMut for Node { fn deref_mut(&mut self) -> &mut Words { Arc::make_mut(&mut self.words) } }

#[derive(Clone)]
pub struct Node {
    /// The same thing has the same key in every map, so a pick, a fold, or a picture outlives an update.
    pub key: u64,
    pub words: Arc<Words>,
    pub what: What,
    pub kind: Kind,
    /// What it looks like outside a list.
    pub full: Kind,
    /// When something last happened to it, in seconds, or 0.
    pub time: i64,
    pub state: State,
    /// How long it has been that way, where that's known.
    pub since: i64,
    /// The most pressing state in this branch, so a folded or far branch still shows it.
    pub hot: State,
    /// What this branch adds to the one above.
    up: State,
    /// Its name is all that's shown: no peek, and no picture.
    pub hidden: bool,
    /// It failed or was stopped, so it doesn't count as done.
    pub stopped: bool,
    /// Its file isn't on the disk any more.
    pub gone: bool,
    pub hue: f32,
    pub par: u32,
    pub kids: Vec<u32>,
    pub depth: usize,
    /// How many things and how many chats are in this branch.
    pub inside: u32,
    pub chats: u32,
    /// Open unless he says otherwise, and open now.
    pub usual: bool,
    pub open: bool,
    /// One of the small cards in an open list.
    pub tucked: bool,
    pub fan: Fan,
    pub cols: usize,
    /// How far apart the cards in this list are: pictures need more room than names.
    pub step: (f32, f32),
    pub r: Rect,
    /// The whole branch's width, and the drop above this card.
    pub bw: f32,
    pub gap: f32,
    bh: f32,
    mid: f32,
    rows: Vec<Row>,
}

/// What one card says, for a tree in which no card came, went, or moved.
#[derive(Clone)]
pub struct Says { pub i: u32, pub words: Arc<Words>, time: i64, state: State, since: i64, hot: State, stopped: bool, gone: bool, inside: u32, chats: u32 }
impl Says {
    pub fn of(i: u32, n: &Node) -> Says { Says { i, words: n.words.clone(), time: n.time, state: n.state, since: n.since, hot: n.hot, stopped: n.stopped, gone: n.gone, inside: n.inside, chats: n.chats } }
    /// Whether the card says anything else now, and whether any of that is drawn. Only the time something last happened
    /// isn't. A new path is where a click goes.
    pub fn news(&self, n: &Node) -> (bool, bool) {
        let (same, w) = (Arc::ptr_eq(&n.words, &self.words), &self.words);
        let looks = !same && (&n.name, &n.say, &n.when, &n.logo, &n.path) != (&w.name, &w.say, &w.when, &w.logo, &w.path)
            || (n.state, n.since, n.hot, n.stopped, n.gone, n.inside, n.chats) != (self.state, self.since, self.hot, self.stopped, self.gone, self.inside, self.chats);
        (looks || n.time != self.time, looks)
    }
    /// Puts it on its card.
    pub fn put(self, n: &mut Node) { (n.words, n.time, n.state, n.since, n.hot, n.stopped, n.gone, n.inside, n.chats) = (self.words, self.time, self.state, self.since, self.hot, self.stopped, self.gone, self.inside, self.chats) }
}

impl Node {
    /// The same card in the same place, and not hidden or shown since.
    pub fn stands_as(&self, o: &Node) -> bool {
        (self.key, self.par, self.what, self.full, self.usual, self.hidden, self.hue, self.kids.len()) == (o.key, o.par, o.what, o.full, o.usual, o.hidden, o.hue, o.kids.len()) && self.link == o.link && (!self.hidden || self.name == o.name)
    }
}

#[derive(Clone, Default)]
struct Row { ks: Vec<u32>, w: f32, split: Option<f32>, off: f32, gap: f32 }

#[derive(Clone, Debug)]
pub struct Spine { pub area: u32, pub x: f32, pub top: f32, pub bottom: f32, pub items: Vec<u32> }

#[derive(Default, Clone)]
pub struct Tree {
    pub nodes: Vec<Node>,
    pub at: HashMap<u64, u32>,
    /// What's drawn, parents first.
    pub shown: Vec<u32>,
    pub spines: Vec<Spine>,
    /// Counts from the same filtered projects as the sidebar, including the quiet list.
    pub project_counts: HashMap<u32,usize>,
    pub(crate) reserved: HashMap<u32, crate::depth::Geometry>,
    pub has_hours: std::collections::HashSet<u64>,
    pub sidebar: crate::sidebar::Sidebar,
    pub overview: bool,
    pub pair: Option<u64>,
    pub pair_space: f32,
    /// The project laid out beside that one, and whether he's looking at it, so it can't be swapped for another.
    pub(crate) beside: Option<u64>,
    pub(crate) hold: bool,
    pub summaries: Vec<Option<Box<crate::depth::Summary>>>,
    pub bounds: Rect,
    // Projection only. Reader updates, search, and Library links keep their original indices.
    included: Vec<bool>,
    pub root: u32,
    skip: Option<u32>,
    /// How much a branch's height counts against its width. The one that fits the window best is found by trying a few.
    tall: f32,
}

fn size(k: Kind) -> (f32, f32) {
    match k {
        Kind::Pc => (300., 92.),
        Kind::Area => (240., 74.),
        Kind::Project => (296., 104.),
        Kind::Folder => (230., 70.),
        Kind::Chat => (240., 104.),
        Kind::File => (204., 152.),
        Kind::More => (166., 44.),
        Kind::Mini => (176., 38.),
    }
}
pub fn gap(k: Kind) -> f32 { match k { Kind::Pc => 106., Kind::Area => 90., Kind::Project => 60., Kind::Folder | Kind::More => 40., Kind::Chat => 26., _ => 0. } }
fn drop_(k: Kind) -> f32 { match k { Kind::Pc => 150., Kind::Area => 132., Kind::Project => 72., _ => 84. } }
const HANG: f32 = 46.;
/// The room his screen has for the map.
const WINDOW: (f32, f32) = (2316., 1400.);
/// How far under a list the panel with its cards starts.
const PANEL: f32 = 32.;

/// The same for the same words, in every run: a chat keeps its key, and a project its colour.
pub fn key(s: &str) -> u64 { s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3)) }

impl Tree {
    pub fn add(&mut self, par: u32, id: &str, what: What, kind: Kind, name: String, hue: f32) -> u32 {
        let i = self.nodes.len() as u32;
        let depth = if par == NONE { 0 } else { self.nodes[par as usize].kids.push(i); self.nodes[par as usize].depth + 1 };
        let key = key(id);
        self.at.insert(key, i);
        self.nodes.push(Node { key, words: Arc::new(Words { id: id.into(), name, say: String::new(), when: String::new(), path: None, logo: None, link: None }), what, kind, full: kind, time: 0, state: State::Quiet, since: 0, hot: State::Quiet, up: State::Quiet, hidden: false, stopped: false, gone: false, hue: hue.rem_euclid(360.), par, kids: vec![], depth, inside: 0, chats: 0, usual: false, open: false, tucked: false, fan: Fan::None, cols: 0, step: (184., 46.), r: Rect::default(), bw: 0., gap: 0., bh: 0., mid: 0., rows: vec![] });
        i
    }

    /// Where the branch under `i` ends. Everything in a branch comes right after its top.
    pub fn end(&self, i: u32) -> u32 {
        let next = i as usize + 1;
        (next + self.nodes[next..].iter().take_while(|n| n.par != NONE && n.par >= i).count()) as u32
    }

    /// Copy a whole branch of another tree in under `par`.
    pub fn graft(&mut self, par: u32, from: &Tree, top: u32) -> u32 {
        let at = self.nodes.len() as u32;
        let (deep, was) = (self.nodes[par as usize].depth + 1, from.nodes[top as usize].depth);
        for (i, n) in from.nodes[top as usize..from.end(top) as usize].iter().enumerate() {
            let mut n = n.clone();
            n.par = if i == 0 { par } else { n.par - top + at };
            for k in &mut n.kids { *k = *k - top + at }
            n.depth = n.depth - was + deep;
            self.at.insert(n.key, at + i as u32);
            self.nodes.push(n);
        }
        self.nodes[par as usize].kids.push(at);
        at
    }

    /// Put everything under the top of `new` under `p`, where `from..to` was. `kids` is which of the children of `p` that is.
    pub fn splice(&mut self, p: u32, (from, to): (u32, u32), kids: std::ops::Range<usize>, new: Tree) {
        for n in &self.nodes[from as usize..to as usize] { self.at.remove(&n.key); }
        let more = new.nodes.len() as i64 - 1 - (to - from) as i64;
        let moved = |i: u32| if i != NONE && i >= to { (i as i64 + more) as u32 } else { i };
        if more != 0 {
            for n in &mut self.nodes { n.par = moved(n.par); for k in &mut n.kids { *k = moved(*k) } }
            for i in self.at.values_mut() { *i = moved(*i) }
        }
        let here = |i: u32| if i == 0 { p } else { i - 1 + from };
        let mut new = new.nodes.into_iter();
        let top = new.next().unwrap();
        self.nodes[p as usize].kids.splice(kids, top.kids.into_iter().map(here));
        let new: Vec<Node> = new.map(|mut n| { n.par = here(n.par); for k in &mut n.kids { *k = here(*k) } n }).collect();
        for (i, n) in new.iter().enumerate() { self.at.insert(n.key, from + i as u32); }
        self.nodes.splice(from as usize..to as usize, new);
    }

    pub fn find(&self, key: u64) -> Option<u32> { self.at.get(&key).copied() }

    pub fn included(&self, i: u32) -> bool {
        Some(i) != self.skip && (self.included.is_empty() || self.included[i as usize])
    }

    pub fn children(&self, i: u32) -> impl Iterator<Item=u32> + '_ {
        let n=&self.nodes[i as usize];
        let inline = self.pair.is_some() && n.full==Kind::Chat
            && n.kids.iter().any(|&k| self.nodes[k as usize].full==Kind::Chat);
        n.kids.iter().copied().filter(move |&k| self.included(k)
            && !(inline && self.nodes[k as usize].full==Kind::File))
    }

    pub fn on_laptop(&self, mut i: u32) -> bool {
        while i != NONE {
            let n = &self.nodes[i as usize];
            if n.id.as_ref() == "laptop" { return true }
            i = n.par;
        }
        false
    }

    /// A pick borrows just its route, including through an otherwise quiet list.
    pub fn project(&mut self, moving: bool, laptop: bool, picked: Option<u32>) -> bool {
        let area = self.find(key("laptop"));
        let root = if laptop { area.unwrap_or(0) } else { 0 };
        let skip = area.filter(|_| !laptop);
        let changed = (root, skip) != (self.root, self.skip);
        (self.root, self.skip) = (root, skip);
        let mut keep = Vec::new();
        if laptop && area.is_none() {
            keep.resize(self.nodes.len(), false);
            keep[0] = true;
        } else if moving {
            keep.resize(self.nodes.len(), false);
            keep[root as usize] = true;
            if let Some(i) = picked { keep[i as usize] = true }
            for (i, n) in self.nodes.iter().enumerate().rev() {
                keep[i] |= matches!(n.state, State::Working | State::Waiting);
                // A list of files belongs to the chat above it. A quiet helper is a
                // separate branch, even when its lead is working.
                if !n.hidden && matches!(n.what, What::File | What::Picture | What::Page) {
                    let mut parent = n.par;
                    while parent != NONE {
                        let p = &self.nodes[parent as usize];
                        if p.what != What::List {
                            keep[i] |= !p.hidden && matches!(p.what, What::Chat | What::Session | What::Helper)
                                && matches!(p.state, State::Working | State::Waiting);
                            break
                        }
                        parent = p.par;
                    }
                }
                if keep[i] && n.par != NONE { keep[n.par as usize] = true }
            }
        }
        if self.included == keep { return changed }
        self.included = keep;
        true
    }

    /// The small cards of an open list, without the ones he opened, which stand beside it as whole cards.
    pub fn small(&self, i: u32) -> impl Iterator<Item = u32> + '_ {
        self.children(i).filter(|k| self.nodes[*k as usize].tucked)
    }

    /// The panel behind an open list's small cards.
    pub fn panel(&self, i: u32) -> Option<Rect> {
        let o = &self.nodes[i as usize];
        let n = self.small(i).count();
        let first = self.nodes[self.small(i).next()? as usize].r;
        Some(Rect::new(first.x - 14., first.y - 14., o.cols as f32 * o.step.0 + 20., n.div_ceil(o.cols) as f32 * o.step.1 + 20.))
    }

    /// Each branch's most pressing state, from the leaves up. A child always comes after its parent.
    pub fn heat(&mut self) { for i in (0..self.nodes.len()).rev() { self.heat_one(i) } }

    /// The same for one card, once everything under it is right.
    pub fn heat_one(&mut self, i: usize) {
        let o = &self.nodes[i];
        // What's carried up is only what's at work or waits on him. A helper that failed is its chat's to mend, so it's
        // red on its own card and in the list that holds it, and not all the way to the top.
        let (mut hot, mut up, mut inside, mut chats) = (o.state, if matches!(o.state, State::Asked | State::Failed | State::Missed) { State::Quiet } else { o.state }, 0, 0);
        for k in &o.kids {
            let n = &self.nodes[*k as usize];
            up = up.max(n.up);
            hot = hot.max(if o.what == What::List && n.hot == State::Failed { n.hot } else { n.up });
            inside += n.inside + (n.what != What::List && !n.gone) as u32;
            chats += n.chats + matches!(n.what, What::Chat | What::Session) as u32;
        }
        let o = &mut self.nodes[i];
        (o.hot, o.up, o.inside, o.chats) = (hot, up, inside, chats);
    }

    /// The cards that say something else than in `old`, and whether any of that is drawn. None if a card came, went, moved,
    /// was hidden, or is hidden and called something else: then all of it has to be sent.
    pub fn news(&self, old: &Tree) -> Option<(Vec<u32>, bool)> {
        if self.nodes.len() != old.nodes.len() { return None }
        let (mut v, mut drawn) = (vec![], false);
        for (i, (n, o)) in self.nodes.iter().zip(&old.nodes).enumerate() {
            if !n.stands_as(o) { return None }
            let (any, looks) = Says::of(0, o).news(n);
            if any { v.push(i as u32) }
            drawn |= looks;
        }
        Some((v, drawn))
    }

    pub fn layout(&mut self) { self.arrange(None) }

    /// A live refresh can reuse space. An explicit change of folds still gets a fresh fit.
    pub fn layout_after(&mut self, old: &Tree) { self.arrange((old.shown.len() > 1).then_some(old)) }

    fn arrange(&mut self, old: Option<&Tree>) {
        self.summaries = crate::depth::summaries(self);
        for i in 0..self.nodes.len() {
            let o = &self.nodes[i];
            let list = o.par != NONE && self.nodes[o.par as usize].kind == Kind::More;
            let tucked = list && !(o.open && !o.kids.is_empty());
            let kind = if i == self.root as usize { Kind::Pc } else if tucked && o.what != What::Picture { Kind::Mini } else { o.full };
            if o.what == What::List && o.kids.first().is_some_and(|k| self.nodes[*k as usize].what == What::Picture) { self.nodes[i].step = (216., 164.) }
            let o = &mut self.nodes[i];
            o.tucked = tucked;
            o.kind = kind;
            (o.r.w, o.r.h) = size(kind);
            if let Some(geometry) = self.reserved.get(&(i as u32)).copied()
                .or_else(|| self.summaries[i].as_deref().map(crate::depth::Geometry::of)) {
                match kind {
                    Kind::Chat => {
                        o.r.w = if self.pair.is_some() {
                            if self.pair_space<1460. {((self.pair_space-100.)/3.).clamp(215.,332.)}
                            else {((self.pair_space-220.)/6.).clamp(212.,334.)}
                        } else {328.};
                        o.r.h = if self.pair.is_some() { geometry.paired(o.r.w) } else { geometry.height };
                    }
                    Kind::Project => {
                        // One new child must fit in a single offset column without moving a neighbor.
                        o.r.w = if self.pair.is_some() {386.} else {390.};
                        o.r.h = if self.pair.is_some() { 56. } else { 150. };
                    }
                    _ => {}
                }
            }
        }
        self.spines.clear();
        self.project_counts.clear();
        if self.overview && self.arrange_projects() { return }
        if let Some(primary) = self.pair.and_then(|k| self.find(k)) {
            self.arrange_chats(primary);
            return
        }
        if let Some(t) = old {
            self.tall = t.tall;
        } else {
            let mut best = (0., 1.7);
            for tall in [0.5, 0.7, 0.9, 1.2, 1.7, 2.4] {
                self.tall = tall;
                self.measure(self.root, None);
                let z = (WINDOW.0 / self.nodes[self.root as usize].bw).min(WINDOW.1 / self.nodes[self.root as usize].bh);
                if z > best.0 * 1.04 { best = (z, tall) }
            }
            self.tall = best.1;
        }
        self.measure(self.root, old);
        self.put(self.root, 0., 0.);
        self.shown.clear();
        let mut row = vec![self.root];
        while !row.is_empty() {
            self.shown.extend(&row);
            row = row.iter().flat_map(|i| { let n = &self.nodes[*i as usize]; if n.open { self.children(*i).collect() } else { vec![] } }).collect();
        }
        self.bounds = self.shown.iter().map(|i| self.nodes[*i as usize].r).reduce(|a, b| a.union(&b)).unwrap();
    }

    /// The project that goes beside this one, if there's room: the busiest, wherever it is. Of those, one from another area
    /// comes first, and then the newest. The one that's there stays until another is busier. By the time alone, two at work would swap places at every line either of them writes.
    fn neighbor(&self, primary: u32) -> Option<u32> {
        if self.pair_space < 1460. { return None }
        let home = self.nodes[primary as usize].par;
        let fits = |&(k, n): &(usize, &Node)| n.full == Kind::Project && k != primary as usize && !n.hidden && !self.on_laptop(k as u32)
            && !n.kids.is_empty() && crate::depth::allowed(self, k as u32);
        let best = self.nodes.iter().enumerate().filter(fits).min_by_key(|(_, n)| (std::cmp::Reverse(n.hot), n.par == home, std::cmp::Reverse(n.time)))?;
        let there = self.beside.and_then(|k| self.find(k)).map(|i| (i as usize, &self.nodes[i as usize])).filter(fits);
        Some(there.filter(|(_, n)| self.hold || n.hot >= best.1.hot).unwrap_or(best).0 as u32)
    }

    /// Whether another project belongs beside the one he's in now.
    pub(crate) fn neighbor_changed(&self) -> bool {
        self.pair.and_then(|k| self.find(k)).is_some_and(|p| self.neighbor(p).map(|i| self.nodes[i as usize].key) != self.beside)
    }

    /// Show one project and a neighbor. Each branch keeps its real parent
    /// indices so that search, the Library, and Back use the same records.
    fn arrange_chats(&mut self, primary: u32) {
        let other = self.neighbor(primary);
        self.beside = other.map(|i| self.nodes[i as usize].key);
        self.shown.clear();
        self.tall=1.7;
        let mut left=0.;
        for i in [Some(primary),other].into_iter().flatten() {
            self.measure(i,None);
            self.put(i,left,0.);
            left += self.nodes[i as usize].bw + 76.;
            let mut next=vec![i];
            while let Some(j) = next.pop() {
                self.shown.push(j);
                if self.nodes[j as usize].open { next.extend(self.children(j)); }
            }
        }
        self.bounds = self.shown.iter().map(|&i|self.nodes[i as usize].r).reduce(|a,b|a.union(&b)).unwrap();
    }

    /// Natural card dimensions in Overview based on what the project actually holds.
    fn overview_card_size(&self, i: u32) -> (f32, f32) {
        let pics = self.reserved.get(&i).map(|g| g.pictures).unwrap_or_else(||
            self.summaries.get(i as usize).and_then(Option::as_deref).map_or(0, |s| s.photos.len()));
        let chart = self.has_hours.contains(&self.nodes[i as usize].key);
        let extra = if self.nodes[i as usize].link.as_ref().is_some_and(|l| !l.caption.is_empty()) { 19. } else { 0. };
        if pics >= 2 { (538., 214. + extra) }
        else if pics == 1 { (538., 158. + extra) }
        else if chart { (320., 154. + extra) }
        else { (320., 106. + extra) }
    }

    /// Give each project group a branch with natural-sized cards, real gaps,
    /// and one clean spine per column. Never stretch cards to fill the window.
    fn arrange_projects(&mut self) -> bool {
        let root = self.root;
        if !self.nodes[root as usize].open { return false }
        let mut groups = Vec::new();
        let mut more = Vec::new();
        let mut counts = HashMap::new();
        let mut shown = 0;
        for i in self.children(root) {
            let n = &self.nodes[i as usize];
            if n.full != Kind::Area { return false }
            if n.hidden {continue}
            let projects = self.sidebar.projects(self,i);
            shown += projects.len();
            counts.insert(i,projects.len());
            if projects.is_empty() && self.sidebar.active() {continue}
            if projects.is_empty() || !n.open { more.push(i) } else { groups.push((i,projects)) }
        }
        counts.insert(root,shown);
        self.project_counts = counts;
        if groups.is_empty() {
            if !self.sidebar.active() { return false }
            self.shown = vec![root];
            self.bounds = self.nodes[root as usize].r;
            return true
        }
        let total = groups.iter().map(|(_,v)| v.len()).sum::<usize>();
        let lines = if total <= 15 { 5 } else { ((total as f32 * 1.55).sqrt().round() as usize).clamp(8, 10) };
        let spine_gutter = 28.;
        let col_gap = 48.;
        let group_gap = 96.;
        let card_gap = 28.;
        let y_area = 164.;
        let y_start = 264.;
        // Precompute natural column widths for each group so narrow columns stay narrow.
        struct GroupPlan { area: u32, cols: Vec<(f32, Vec<(u32, f32, f32)>)>, width: f32 }
        let mut plans = Vec::with_capacity(groups.len());
        for (area, projects) in groups {
            let col_count = projects.len().div_ceil(lines);
            let rows = projects.len().div_ceil(col_count);
            let mut cols = Vec::with_capacity(col_count);
            let mut group_w = 0f32;
            for c in 0..col_count {
                let start = c * rows;
                let end = (start + rows).min(projects.len());
                let mut col_w = 0f32;
                let mut items = Vec::with_capacity(end - start);
                for &p in &projects[start..end] {
                    let (cw, ch) = self.overview_card_size(p);
                    col_w = col_w.max(cw);
                    items.push((p, cw, ch));
                }
                if c > 0 { group_w += col_gap; }
                group_w += spine_gutter + col_w;
                cols.push((col_w, items));
            }
            plans.push(GroupPlan { area, cols, width: group_w.max(264.) });
        }
        let groups_w: f32 = plans.iter().map(|g| g.width).sum::<f32>() + plans.len().saturating_sub(1) as f32 * group_gap;
        let width = groups_w.max(more.len() as f32 * 276.);
        let mut x = (width - groups_w) / 2.;
        let mut bottom = y_area + 52.;
        self.shown.clear();
        self.spines.clear();
        let mut place = |i: u32, rect: Rect, space: f32| {
            self.shown.push(i);
            let node = &mut self.nodes[i as usize];
            node.r = rect;
            node.bw = rect.w;
            node.bh = rect.h;
            node.mid = rect.w / 2.;
            node.tucked = false;
            node.kind = if i == root {Kind::Pc} else {node.full};
            node.gap = space;
            node.fan = Fan::None;
            node.rows.clear();
        };
        place(root, Rect::new(width / 2. - 170., 0., 340., 82.), 0.);
        for plan in plans {
            place(plan.area, Rect::new(x + plan.width / 2. - 132., y_area, 264., 52.), 82.);
            let mut cx = x;
            for (c, (col_w, items)) in plan.cols.into_iter().enumerate() {
                if c > 0 { cx += col_gap; }
                let card_x = cx + spine_gutter;
                let spine_x = card_x - 20.;
                let mut y = y_start;
                let mut last_cy = y_start;
                let mut ids = Vec::with_capacity(items.len());
                for (k, (p, cw, ch)) in items.into_iter().enumerate() {
                    place(p, Rect::new(card_x, y, cw, ch), if k == 0 { 48. } else { card_gap });
                    last_cy = y + ch / 2.;
                    bottom = bottom.max(y + ch);
                    y += ch + card_gap;
                    ids.push(p);
                }
                if !ids.is_empty() {
                    self.spines.push(Spine { area: plan.area, x: spine_x, top: y_start - 14., bottom: last_cy, items: ids });
                }
                cx = card_x + col_w;
            }
            x += plan.width + group_gap;
        }
        let start = (width - more.len() as f32 * 276.) / 2.;
        for (k, area) in more.into_iter().enumerate() {
            place(area, Rect::new(start + k as f32 * 276. + 15., bottom + 48., 246., 52.), 48.);
        }
        self.bounds = self.shown.iter().map(|&i| self.nodes[i as usize].r).reduce(|a, b| a.union(&b)).unwrap();
        true
    }

    fn rows(&self, o: &Node, ks: &[u32], lim: f32) -> (Vec<Row>, f32, f32, f32, f32) {
        let g = gap(o.kind);
        let k = |i: u32| &self.nodes[i as usize];
        let mut rs: Vec<Row> = Vec::new();
        for &i in ks {
            if rs.last().is_none_or(|r| r.w + g + k(i).bw > lim) { rs.push(Row { w: -g, ..Row::default() }) }
            let r = rs.last_mut().unwrap();
            r.ks.push(i);
            r.w += g + k(i).bw;
        }
        let mid = |r: &Row| { let (a, b) = (k(r.ks[0]), k(*r.ks.last().unwrap())); (a.mid + r.w - b.bw + b.mid) / 2. };
        let mut t: f32 = if rs.len() == 1 { mid(&rs[0]) } else { 0. };
        let last = rs.len() - 1;
        for r in &mut rs[..last] {
            let (mut x, mut b) = (0., 1e9);
            for &i in &r.ks {
                x += k(i).bw + g;
                let l: f32 = x - g / 2.;
                if (l - r.w / 2.).abs() < b { b = (l - r.w / 2.).abs(); r.split = Some(l) }
            }
            t = t.max(r.split.unwrap());
        }
        t = t.max(o.r.w / 2.);
        let (mut w, mut h) = (t + o.r.w / 2., o.r.h);
        for r in &mut rs {
            r.off = (t - r.split.unwrap_or_else(|| mid(r))).max(0.);
            w = w.max(r.off + r.w);
            r.gap = ((t - r.off).max(r.off + r.w - t) * 0.075).clamp(drop_(o.kind), 300.);
            if self.pair.is_some() {r.gap=if o.kind==Kind::Project {24.} else {34.};}
            h += r.gap + r.ks.iter().map(|&i| k(i).bh).fold(0., f32::max);
        }
        let score = w.max(self.tall * h) * if rs.len() > 1 { 1.12 } else { 1. };
        (rs, t, w, h, score)
    }

    /// Try the old row breaks first. Indices change when a chat is inserted,
    /// so compare stable keys and put the new indices into each retained row.
    fn reuse_rows(&self, o: &Node, ks: &[u32], old: &Tree, p: &Node) -> Option<(Vec<Row>, f32)> {
        let kid = |i: &u32| &self.nodes[*i as usize];
        // A bulk import needs a new layout, not thousands of cards in one column.
        if p.kids.len().abs_diff(ks.len()) > 2 { return None }
        let same = p.fan == Fan::Row && ks.len() == p.kids.len() && p.kids.iter().zip(ks).all(|(&i, j)| {
            let was = &old.nodes[i as usize];
            let now = kid(j);
            was.key == now.key && was.bw == now.bw && was.mid == now.mid
        });
        let mut rows = if same {
            let mut rows = p.rows.clone();
            let mut ids = ks.iter();
            let mut growth = 0.;
            for r in &mut rows {
                // Take room from the gap just after the taller row. Equally
                // shrinking every gap would move even cards above the change.
                r.gap = (r.gap - growth).max(8.);
                let before = r.ks.iter().map(|&k| old.nodes[k as usize].bh).fold(0., f32::max);
                for k in &mut r.ks { *k = *ids.next()? }
                growth = r.ks.iter().map(|k| kid(k).bh).fold(0., f32::max) - before;
            }
            rows
        } else {
            let (mut rows, mid, width, _, _) = self.rows(o, ks, p.bw);
            let shift = p.mid - mid;
            if shift < 0. || width + shift > p.bw { return None }
            for r in &mut rows { r.off += shift }
            rows
        };
        // Spend spare vertical space on an extra row before pushing the next
        // branch down. Keep a clear strip for the curves between every row.
        let cards = o.r.h + rows.iter().map(|r| r.ks.iter().map(|k| kid(k).bh).fold(0., f32::max)).sum::<f32>();
        let gaps: f32 = rows.iter().map(|r| r.gap).sum();
        if !same && cards + gaps > p.bh {
            let limit = ((p.bh - cards) / rows.len() as f32).max(8.);
            for r in &mut rows { r.gap = r.gap.min(limit) }
        }
        let h = cards + rows.iter().map(|r| r.gap).sum::<f32>();
        Some((rows, h.max(p.bh)))
    }

    fn measure(&mut self, i: u32, old: Option<&Tree>) {
        let o = &self.nodes[i as usize];
        let ks: Vec<_> = if o.open { self.children(i).collect() } else { vec![] };
        for &k in &ks { self.measure(k, old) }
        let o = &self.nodes[i as usize];
        let prior = old.and_then(|t| {
            let p = &t.nodes[t.find(o.key)? as usize];
            (p.kind == o.kind && p.bw > 0. && p.r.w == o.r.w && p.r.h == o.r.h).then_some((t, p))
        });
        let kid = |k: &u32| &self.nodes[*k as usize];
        let (mut fan, mut rows, mut cols) = (match o.kind {
            _ if ks.is_empty() => Fan::None,
            Kind::More => Fan::Grid,
            // An area with nothing open under it is a short column, so the wide ones get the room.
            Kind::Area if ks.iter().all(|k| kid(k).fan == Fan::None) => Fan::Hang,
            Kind::Pc | Kind::Project | Kind::Area => Fan::Row,
            _ if ks.iter().any(|k| !matches!(kid(k).kind, Kind::File | Kind::More) || kid(k).fan != Fan::None) => Fan::Row,
            _ => Fan::Hang,
        }, vec![], 0);
        let (mid, bw, bh);
        match fan {
            Fan::None => (mid, bw, bh) = match prior {
                Some((_, p)) if p.kids.len() <= 1 => (p.mid, p.bw, p.bh),
                _ => (o.r.w / 2., o.r.w, o.r.h),
            },
            Fan::Row => {
                if let Some((p, (rs, h))) = prior.and_then(|(t, p)| Some((p, self.reuse_rows(o, &ks, t, p)?))) {
                    let n = &mut self.nodes[i as usize];
                    (n.fan, n.rows, n.mid, n.bw, n.bh) = (fan, rs, p.mid, p.bw, h);
                    return
                }
                // A single column has no centre lane for a second row's
                // connector. Route down the left, as for a column of files.
                if let Some((_, p)) = prior.filter(|(_, p)| p.mid == o.r.w / 2.
                    && ks.len() <= 4 && ks.iter().all(|k| kid(k).bw + 42. <= p.bw)) {
                    fan = Fan::Hang;
                    let cards = o.r.h + ks.iter().map(|k| kid(k).bh).sum::<f32>();
                    (mid, bw, bh) = (p.mid, p.bw, p.bh.max(cards + 12. * ks.len() as f32));
                } else {
                    let tot: f32 = ks.iter().map(|k| kid(k).bw + gap(o.kind)).sum();
                    let most = if self.pair.is_some() && ks.len()<=3 { 1 } else if o.kind == Kind::Pc { 2 } else { ks.len().min(40) };
                    let best = (1..=most).map(|n| self.rows(o, &ks, if n == 1 { 1e9 } else { tot / n as f32 * 1.15 })).reduce(|a, b| if b.4 < a.4 { b } else { a }).unwrap();
                    rows = best.0;
                    (mid, bw, bh) = (best.1, best.2, best.3);
                }
            }
            Fan::Hang => {
                mid = o.r.w / 2.;
                bw = o.r.w.max(42. + ks.iter().map(|k| kid(k).bw).fold(0., f32::max));
                bh = o.r.h + ks.iter().map(|k| kid(k).bh + HANG).sum::<f32>();
            }
            Fan::Grid => {
                // The list's small cards on the left, and the ones he opened standing beside them.
                let few = ks.iter().filter(|k| kid(k).tucked).count();
                cols = ((few as f32 * if o.step.1 > 100. { 1.6 } else { 1.1 }).sqrt().ceil() as usize).clamp(2, 48);
                let grid = if few == 0 { o.r.w } else { o.r.w.max(cols as f32 * o.step.0 + 20.) };
                let beside: Vec<&Node> = ks.iter().map(kid).filter(|k| !k.tucked).collect();
                mid = grid / 2.;
                bw = grid + beside.iter().map(|k| k.bw + gap(o.kind)).sum::<f32>();
                let deep = if few == 0 { 0. } else { few.div_ceil(cols) as f32 * o.step.1 + 20. };
                bh = o.r.h + PANEL + beside.iter().map(|k| k.bh).fold(deep, f32::max);
            }
        }
        let o = &mut self.nodes[i as usize];
        (o.fan, o.rows, o.cols, o.mid, o.bw, o.bh) = (fan, rows, cols, mid, bw, bh);
    }

    fn put(&mut self, i: u32, x: f32, y: f32) {
        let ks: Vec<_> = if self.nodes[i as usize].open { self.children(i).collect() } else { vec![] };
        let o = &mut self.nodes[i as usize];
        o.r.x = x + o.mid - o.r.w / 2.;
        o.r.y = y;
        let (h, fan, cols, rows) = (o.r.h, o.fan, o.cols, std::mem::take(&mut o.rows));
        let g = gap(o.kind);
        match fan {
            Fan::None => {}
            Fan::Row => {
                let mut yy = y + h;
                for r in &rows {
                    let mut k0 = x + r.off;
                    yy += r.gap;
                    for &k in &r.ks {
                        self.nodes[k as usize].gap = r.gap;
                        self.put(k, k0, yy);
                        k0 += self.nodes[k as usize].bw + g;
                    }
                    yy += r.ks.iter().map(|&k| self.nodes[k as usize].bh).fold(0., f32::max);
                }
            }
            Fan::Hang => {
                let cards = h + ks.iter().map(|&k| self.nodes[k as usize].bh).sum::<f32>();
                let space = ((self.nodes[i as usize].bh - cards) / ks.len() as f32).min(HANG);
                let mut k0 = y + h + space;
                for k in ks {
                    self.nodes[k as usize].gap = space;
                    self.put(k, x + 42., k0);
                    k0 += self.nodes[k as usize].bh + space;
                }
            }
            Fan::Grid => {
                let step = self.nodes[i as usize].step;
                let (mut n, mut beside) = (0, x + self.nodes[i as usize].mid * 2. + g);
                for k in ks {
                    if self.nodes[k as usize].tucked {
                        self.put(k, x + 14. + (n % cols) as f32 * step.0, y + h + PANEL + 14. + (n / cols) as f32 * step.1);
                        n += 1;
                    } else {
                        self.nodes[k as usize].gap = PANEL;
                        self.put(k, beside, y + h + PANEL);
                        beside += self.nodes[k as usize].bw + g;
                    }
                }
            }
        }
        self.nodes[i as usize].rows = rows;
    }

    pub fn path_up(&self, mut i: u32) -> Vec<u32> {
        let mut v = vec![];
        while i != NONE { v.push(i); if i == self.root { break } i = self.nodes[i as usize].par }
        v
    }

    pub fn branch(&self, i: u32) -> Vec<u32> {
        let mut v = vec![i];
        let mut n = 0;
        while n < v.len() { v.extend(&self.nodes[v[n] as usize].kids); n += 1 }
        v
    }
}

#[cfg(test)]
mod refresh_tests {
    use super::*;

    #[test]
    fn overview_counts_quiet_projects_with_the_sidebar_and_honors_filters() {
        let mut t = Tree::default();
        let pc = t.add(NONE,"pc",What::Pc,Kind::Pc,"PC".into(),0.);
        let area = t.add(pc,"projects",What::Area,Kind::Area,"Building".into(),0.);
        t.nodes[pc as usize].open = true;
        t.nodes[area as usize].open = true;
        t.overview = true;
        let quiet = t.add(area,"quiet",What::List,Kind::More,"Quiet projects".into(),0.);
        for i in 0..18 {
            let id = t.add(if i < 4 { area } else { quiet },&format!("p{i}"),What::Project,Kind::Project,format!("Card {i}"),0.);
            t.nodes[id as usize].hidden = i == 17;
        }
        for (query, count) in [("",17), ("card 12",1), ("card 17",0), ("",17)] {
            t.sidebar.query = query.into();
            t.layout();
            assert_eq!(t.project_counts[&area],count);
            assert_eq!(t.project_counts[&pc],count);
            assert_eq!(t.sidebar.projects(&t,area).len(),count);
        }
    }

    fn example(count: usize) -> Tree {
        let mut t = Tree::default();
        let pc = t.add(NONE, "pc", What::Pc, Kind::Pc, "Computer".into(), 0.);
        for area in 0..3 {
            let a = t.add(pc, &format!("a{area}"), What::Area, Kind::Area, "Area".into(), 0.);
            for project in 0..2 {
                let p = t.add(a, &format!("p{area}{project}"), What::Project, Kind::Project, "Project".into(), 0.);
                for chat in 0..if area == 1 && project == 0 { count } else { 2 } {
                    t.add(p, &format!("c{area}{project}{chat}"), What::Chat, Kind::Chat, "Chat".into(), 0.);
                }
            }
        }
        for n in &mut t.nodes { n.open = !n.kids.is_empty() }
        t
    }

    fn check_refresh(old: &Tree, count: usize) -> Tree {
        let mut next = example(count);
        next.layout_after(old);
        for &i in &old.shown {
            let n = &old.nodes[i as usize];
            if !n.id.starts_with("c10") {
                assert_eq!(n.r, next.nodes[next.find(n.key).unwrap() as usize].r, "{} moved with {count} chats", n.id);
            }
        }
        for (k, &i) in next.shown.iter().enumerate() {
            let n = &next.nodes[i as usize];
            for &j in &next.shown[..k] { assert!(!n.r.intersects(&next.nodes[j as usize].r)) }
            assert!(n.par == NONE || n.r.y > next.nodes[n.par as usize].r.bottom());
        }
        next
    }

    #[test]
    fn adding_to_a_small_or_large_project_keeps_its_neighbours_still() {
        for count in 0..16 {
            let mut old = example(count);
            old.layout();
            let next = check_refresh(&old, count + 1);
            check_refresh(&next, count);
        }
    }

    #[test]
    fn one_chat_arriving_or_leaving_keeps_neighbouring_branches_still() {
        let mut old = example(2);
        old.layout();
        for count in [3, 2, 1, 2, 3] { old = check_refresh(&old, count) }
    }

    #[test]
    fn first_map_isnt_constrained_by_the_loading_card() {
        let mut loading = Tree::default();
        loading.add(NONE, "pc", What::Pc, Kind::Pc, "Computer".into(), 0.);
        loading.layout();
        let mut t = example(6);
        t.layout_after(&loading);
        let mut expected = example(6);
        expected.layout();
        assert_eq!(t.bounds, expected.bounds);
    }
}

#[test]
fn moving_includes_a_working_chats_files_but_not_a_quiet_helpers_files() {
    let mut t = Tree::default();
    let pc = t.add(NONE, "pc", What::Pc, Kind::Pc, "PC".into(), 0.);
    let chat = t.add(pc, "chat", What::Chat, Kind::Chat, "Garden".into(), 0.);
    let list = t.add(chat, "list", What::List, Kind::More, "Files".into(), 0.);
    let paper = t.add(list, "paper", What::File, Kind::File, "Plans".into(), 0.);
    let photo = t.add(chat, "photo", What::Picture, Kind::File, "Garden".into(), 0.);
    let helper = t.add(chat, "other", What::Helper, Kind::Chat, "Other".into(), 0.);
    let other = t.add(helper, "other-file", What::File, Kind::File, "Quiet".into(), 0.);
    for state in [State::Working, State::Waiting, State::Quiet] {
        t.nodes[chat as usize].state = state;
        t.project(true, false, None);
        for i in [chat, list, paper, photo] { assert_eq!(t.included(i), state != State::Quiet) }
        for i in [helper, other] { assert!(!t.included(i)) }
    }
    t.project(true, false, Some(other));
    assert!(t.included(other) && t.included(helper) && !t.included(paper));
}

#[cfg(test)]
mod level_tests {
    use super::*;

    #[test]
    fn overview_wraps_at_twelve_and_sixty_and_chats_keep_their_real_parents() {
        for total in [12,60] {
            let mut t=Tree::default();
            let root=t.add(NONE,"pc",What::Pc,Kind::Pc,"Main PC".into(),0.);
            for a in 0..3 {
                let area=t.add(root,&format!("group{a}"),What::Area,Kind::Area,"Group".into(),0.);
                for k in 0..total/3 {
                    let project=t.add(area,&format!("p{a}-{k}"),What::Project,Kind::Project,format!("Project {k}"),0.);
                    let lead=t.add(project,&format!("lead{a}-{k}"),What::Chat,Kind::Chat,"Lead".into(),0.);
                    for j in 0..3 {
                        t.add(lead,&format!("helper{a}-{k}-{j}"),What::Helper,Kind::Chat,"Child".into(),0.);
                    }
                }
            }
            let extra=t.add(root,"extra",What::Area,Kind::Area,"More".into(),0.);
            t.add(extra,"other",What::Folder,Kind::Folder,"Other".into(),0.);
            let pic_lead = t.find(key("lead0-0")).unwrap();
            let pic = t.add(pic_lead, "pic0", What::Picture, Kind::File, "shot.png".into(), 0.);
            t.nodes[pic as usize].path = Some("shot.png".into());
            let other = t.find(key("lead0-3")).unwrap();
            for id in ["photo-a", "photo-b"] {
                let photo = t.add(other, id, What::Picture, Kind::File, "other.png".into(), 0.);
                t.nodes[photo as usize].path = Some("other.png".into());
            }
            t.has_hours.insert(key("p0-1"));
            for n in &mut t.nodes {n.open=!n.kids.is_empty()}
            t.overview=true;
            t.layout();
            assert_eq!(t.shown.len(),total+5);
            let single = t.nodes[t.find(key("p0-0")).unwrap() as usize].r;
            let stack = t.nodes[t.find(key("p0-3")).unwrap() as usize].r;
            assert_eq!(single.w, stack.w);
            assert!(single.h < stack.h);
            assert!(t.nodes[t.find(key("p0-0")).unwrap() as usize].r.w > t.nodes[t.find(key("p0-1")).unwrap() as usize].r.w);
            assert!(t.nodes[t.find(key("p0-1")).unwrap() as usize].r.h > t.nodes[t.find(key("p0-2")).unwrap() as usize].r.h);
            assert_eq!(t.spines.iter().map(|s| s.items.len()).sum::<usize>(), total);
            for (k,&i) in t.shown.iter().enumerate() {
                for &j in &t.shown[..k] { assert!(!t.nodes[i as usize].r.intersects(&t.nodes[j as usize].r)); }
            }
            let before=t.path_up(t.find(key("helper0-0-1")).unwrap());
            t.overview=false;
            t.pair=Some(key("p0-0"));
            for width in [2226.,1617.,1006.] {
                t.pair_space=width;
                t.layout();
                assert_eq!(t.shown.len(),if width>1400. {10} else {5});
                assert_eq!(t.path_up(t.find(key("helper0-0-1")).unwrap()),before);
                assert!(t.bounds.w<width);
                for (k,&i) in t.shown.iter().enumerate() {
                    for &j in &t.shown[..k] { assert!(!t.nodes[i as usize].r.intersects(&t.nodes[j as usize].r)); }
                }
            }
        }
    }
}
