//! Library reads chosen folders on demand or an explicitly configured catalogue.

mod scan;
mod covers;
mod browse;
use browse::{Browse, FOLD, TODAY, MISSES};
mod data;
pub(crate) mod db;
mod filters;
use filters::{Filters, ACTIVITY, SCOPE, RESET};
mod find;
mod loans;
mod page;
mod pairs;
mod shelf;
mod research;
mod turn;

use crate::app::App;
use crate::open::{self, Act};
use crate::tree::{Kind, NONE, Node, Tree, What, key};
use crate::{Books as Page, Column, Day, Fact, Home, Main, Mark, Place, Said, Shelf, Stop, Top, Who};
use data::{Books, KINDS, LOADED, OPENED, RAN, STATES, WAYS};
use page::Block;
use shelf::{Ask as Line, Desk, Inside, Lines, Parts, Pics, Rows, Tile, day, first_lines, first_picture, list, many, moment, number, since};
use slint::{ComponentHandle, ModelRc, SharedString};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

/// What a link says when it leads to anything but a report that shows.
const ELSEWHERE: &str = "That link can't be opened from here.";

const UNCHECKED: &str = "What's private in here is still being checked. It shows by itself as soon as that's done.";
const SHELVES: i32 = 0;
const LIST: i32 = 1;
const READ: i32 = 2;
const USED: i32 = 3;
const ORDER: i32 = 4;
const FINDS: i32 = 5;
const RESEARCH: i32 = 6;
const ALL: usize = KINDS.len();
/// Lines at the side: subjects, projects, months, kinds, and the pages.
const SUBJECT: i32 = 1;
const PROJECT: i32 = 2;
const MONTH: i32 = 3;
const KIND: i32 = 4;
const GO: i32 = 5;
const ASIDE: i32 = 6;
const NEW: i32 = 7;

/// A test never opens, copies, or shows anything outside the window.
pub static ONLY_LOOK: AtomicBool = AtomicBool::new(false);

/// The search that counts now. Lines asked for by an older one aren't looked up.
static SEARCH: AtomicU32 = AtomicU32::new(0);

/// Where he is. Going back brings all of it back.
#[derive(Clone, PartialEq, Default)]
struct Here { research: research::View, return_map: bool, linked: bool, filters: Filters, page: i32, typed: String, kind: Option<usize>, by: i32, sort: i32, filter: Option<(i32, i32)>, chat: Option<String>, picked: Option<i64>, span: usize, used_sort: i32, used_tab: i32, state: i32, list_y: i32, grid_y: i32,
    /// Usage of reports, with who opened each one last. `open_tab` is the tab that's open, and `within` is how far back: two weeks, one, or today.
    opens: bool, open_tab: i32, within: usize }

impl Here {
    fn reports(&self) -> bool { self.page == USED && self.opens }
    /// A list with the details beside it.
    fn listing(&self) -> bool { self.page == LIST || self.reports() }
    /// The same place in newer data. It holds no name: a chat and a piece are kept by their ids, and what they're called is
    /// looked up each time it's shown. A subject or a project is a number in a list, so that's found again by its name.
    /// A report that's private now, or gone from the file, can't be open for reading any more.
    fn renew(&mut self, old: &Books, new: &Books) {
        if self.research.selected.as_ref().is_some_and(|id| !new.finds.iter().any(|f| f.id == *id)) {
            self.research = Default::default();
        }
        let find = |was: &[String], now: &[String], i: i32| { let n = was.get(i as usize)?; now.iter().position(|s| s == n).map(|i| i as i32) };
        let remap = |(w, i)| match w { SUBJECT => find(&old.subjects, &new.subjects, i).map(|i| (w, i)), PROJECT => find(&old.projects, &new.projects, i).map(|i| (w, i)), _ => Some((w, i)) };
        self.filter = self.filter.and_then(remap);
        self.filters.groups = self.filters.groups.iter().copied().filter_map(remap).collect();
        let now = self.picked.map(|id| new.at.get(&id).map(|i| &new.pieces[*i as usize]));
        if self.page == READ {
            match now {
                Some(Some(p)) => if p.shut() { *self = Here::listed(p, self.by) },
                _ => *self = Here { by: self.by, state: -1, ..Default::default() },
            }
        } else if let Some(None) = now { self.picked = None }
    }
    /// A piece that can't be read, picked in the list it's in, where what may be said of it is.
    fn listed(p: &data::Piece, by: i32) -> Here {
        let place = place_of(p);
        let mut filters = Filters::default();
        if p.hidden() && !p.private { filters.change(SCOPE,5); }
        Here { filters, page: LIST, filter: (place > 0).then_some((ASIDE, place)), kind: Some(p.kind), picked: Some(p.id), by, state: -1, ..Default::default() }
    }
}

/// What newer data hides that older data showed: whether a name has to go at once, and whether anything has to.
fn hides(old: &Books, new: &Books) -> (bool, bool) {
    // A withdrawn or re-reviewed finding must also leave the page immediately.
    let now = !new.finds.starts_with(&old.finds) || old.pieces.iter().any(|p| !p.private && new.at.get(&p.id).is_some_and(|i| { let q = &new.pieces[*i as usize]; q.private || q.hidden() && !p.hidden() })) || old.names.keys().any(|c| data::named(&old.names, c).is_some() && data::named(&new.names, c).is_none())
        || !old.pictures.is_subset(&new.pictures);
    (now, now || old.pieces.iter().any(|p| !new.at.contains_key(&p.id)))
}

/// Whether newer data has the report he's reading no more, or was made for another version of it than the one on the page.
fn lost(here: &Here, old: &Books, new: &Books) -> bool {
    let at = |b: &Books| here.picked.and_then(|id| b.at.get(&id)).map(|i| { let p = &b.pieces[*i as usize]; (p.gone, p.sha.clone()) });
    here.page == READ && at(old) != at(new)
}
/// Why the report he had open isn't any more, if newer data took it away.
fn closed(id: i64, new: &Books) -> Option<&'static str> {
    match new.at.get(&id).map(|i| &new.pieces[*i as usize]) {
        None => Some("The report you had open isn't in the Library right now, so it was closed."),
        Some(p) if p.private => Some("The report you had open is private now, so it was closed."),
        Some(p) if p.shut() => Some("The report you had open can't show its text any more, so it was closed."),
        Some(_) => None,
    }
}
/// Where the part at the top of the page is in a newer version of the report, and whether it's that very part. When that one
/// was changed, it's the nearest above it that wasn't. None when all down to there is as it was, so nothing has to move.
fn place(old: &[Block], new: &[Block], top: usize) -> Option<(usize, bool)> {
    let top = top.min(old.len().checked_sub(1)?);
    // A picture often has no words, and then it's known by its file.
    let is = |b: &Block| match b { Block::Picture(p, _) | Block::Row { picture: Some(p), .. } if b.plain().trim().is_empty() => p.to_string_lossy().into_owned(), b => b.plain() };
    let (old, new): (Vec<_>, Vec<_>) = (old[..=top].iter().map(is).collect(), new.iter().map(is).collect());
    if new.starts_with(&old) { return None }
    // Two parts can say the same, so it's the one with the most above it the same too, and then the nearest.
    let alike = |i: usize, k: usize| new[..=i].iter().rev().zip(old[..=k].iter().rev()).take_while(|(a, b)| a == b).count();
    (0..=top).rev().filter(|k| !old[*k].trim().is_empty()).find_map(|k| (0..new.len()).filter(|i| new[*i] == old[k]).max_by_key(|i| (alike(*i, k), std::cmp::Reverse(i.abs_diff(k)))).map(|i| (i, k == top)))
}

/// A piece that's been read: its parts, and who used it.
struct Opened { id: i64, kept_back: bool, blocks: Rc<Vec<Block>>, trouble: String, uses: data::Uses }

struct Library {
    ui: slint::Weak<Main>,
    app: Rc<RefCell<App>>,
    desk: Rc<Desk>,
    here: Here,
    browse: Browse,
    back: Vec<Here>,
    ahead: Vec<Here>,
    trouble: String,
    /// Read, but the page he's on was made before it.
    newer: Option<Arc<Books>>,
    stamp: Option<data::Stamp>,
    /// Who opened what, made for the data that shows, and the log it came from.
    log: Arc<loans::Log>,
    loaned: loans::Stamp,
    /// What the chats are called here: the file's names, with "A private chat" for each one the map hides or can't confirm.
    /// Every page goes by these and never by the file's. Beside them, which ones those were, and for which data.
    names: Rc<HashMap<String, String>>,
    shut: Vec<bool>,
    names_for: Arc<Books>,
    /// Only the log is being read.
    lending: bool,
    reading: bool,
    closed_generation: u32,
    /// What the list holds, in order, and what was looked for.
    ids: Vec<u32>,
    found: find::Found,
    /// What was last sent to be looked for, and the thread that looks.
    looking: Option<String>,
    finder: Sender<(Arc<Books>, String)>,
    liner: Sender<Line>,
    lines: Option<Rc<Lines>>,
    /// The top of each shelf's first piece: its words, and its first picture.
    tops: HashMap<i64, (String, Option<PathBuf>)>,
    topped: std::collections::HashSet<i64>,
    opened: Option<Opened>,
    asked: Option<i64>,
    /// Set by Read or a direct click only, never by preview, refresh, Next or navigation.
    named: Option<i64>,
    covers: Rc<covers::Covers>,
    shots: Rc<Pics>,
    /// The same, small, for the shelves: a full one takes 4 MB twice over to be shown 154 wide.
    small: Rc<Pics>,
    logos: Rc<Pics>,
    /// Which piece's parts are on the page, from where to where, and from which file.
    laid: (i64, usize, usize, i64),
    /// What he was reading when newer data came in, so the new version can open at the same place.
    kept: Option<(i64, Rc<Vec<Block>>)>,
    /// Goes up when something is hidden. What a thread was asked before that isn't shown any more.
    hidden: u32,
    top: i32,
    size: (f32, f32),
    note: (String, bool),
    timer: slint::Timer,
    /// The row clicked last, and when.
    pressed: Option<(u32, i32)>,
    /// When he last came to it. What's newer goes straight in if it's read right after that.
    since: std::time::Instant,
    /// Looks for a newer file behind the map too, so it's read and drawn before he comes.
    behind: slint::Timer,
}

thread_local! { static LIBRARY: RefCell<Option<Rc<RefCell<Library>>>> = const { RefCell::new(None) } }

/// Joins the Library to the window. Its data is read in the background, so it's there when he clicks.
pub fn wire(ui: &Main, app: &Rc<RefCell<App>>) {
    let pics = |size, most, checked| { let u = ui.as_weak(); move |which: fn(&Library) -> Rc<Pics>| { let u = u.clone(); Pics::new(size, most, checked, move |generation,i,got| { let _ = u.upgrade_in_event_loop(move |ui| if let Some(l) = library() { let p = which(&l.borrow()); p.arrive(generation,i,got); ui.window().request_redraw() }); }) } };
    let shots = pics((1200, 900), 24 << 20, true)(|l| l.shots.clone());
    let small = pics((320, 240), 8 << 20, true)(|l| l.small.clone());
    let logos = pics((64, 64), 4 << 20, false)(|l| l.logos.clone());
    let p = ui.global::<Page>();
    p.set_local(data::local());
    let u = ui.as_weak();
    p.on_add_folder(move || {
        if data::local() && !ONLY_LOOK.load(Relaxed) {
            if let Some(ui)=u.upgrade() {crate::folders::choose(&ui)}
        }
    });
    p.on_rescan(read);
    let covers=covers::Covers::new(ui.as_weak());
    p.set_covers(ModelRc::from(covers.clone()));
    p.set_thumbnails(ModelRc::new(covers::Thumbnails(covers.clone())));
    p.set_pictures(covers::preference());
    p.on_view(move |pictures| with(&|l|{
        if let Some(ui)=l.ui.upgrade() {
            if !l.reading && l.newer.is_none() { l.covers.reset(l.stamp.map(|stamp|(l.desk.books.clone(),stamp))); }
            ui.global::<Page>().set_pictures(pictures);
            if !covers::remember(pictures) {l.note=("Couldn’t save the view on this PC.".into(),true)}
        }
    }));
    p.set_pics(ModelRc::from(shots.clone()));
    p.set_small(ModelRc::from(small.clone()));
    p.set_logos(ModelRc::from(logos.clone()));
    let l = Library {
        ui: ui.as_weak(), app: app.clone(), desk: Rc::new(Desk { books: Default::default(), tiles: vec![], now: crate::load::now() }), browse: Browse::default(), here: Here { page: LIST, state: -1, ..Default::default() }, back: vec![], ahead: vec![],
        trouble: "Reading what agents know".into(), newer: None, stamp: None, log: Default::default(), loaned: Default::default(), names: Default::default(), shut: vec![], names_for: Default::default(), lending: false, reading: false, closed_generation: 0, ids: vec![], found: Default::default(), looking: None, kept: None, finder: finder(ui), liner: liner(ui), lines: None, tops: Default::default(), topped: Default::default(), opened: None, asked: None, named: None, covers, shots, small, logos, laid: (0, 0, 0, 0), hidden: 0, top: 0, size: (0., 0.), note: Default::default(), timer: Default::default(), pressed: None, since: std::time::Instant::now(), behind: Default::default(),
    };
    LIBRARY.set(Some(Rc::new(RefCell::new(l))));
    // Each does its part and then shows whatever that changed.
    let act = with;
    p.on_go(move |n| act(&|l| l.go(n)));
    p.on_place(move |w, i| act(&|l| l.place(w, i)));
    let u = ui.as_weak();
    p.on_place_beside(move |w, i, y, top, foot, row, right| {
        if let Some(u) = u.upgrade() { use slint::Model; turn::beside(u.global::<Page>().get_places().iter().map(|p| (p.what, p.id)), (w, i), y, (top, foot), row, right, u.window().scale_factor()) }
        act(&|l| l.place(w, i))
    });
    p.on_narrow(move |text| act(&|l| l.browse.text = text.to_string()));
    p.on_browse_order(move |i| act(&|l| l.browse.order = i));
    p.on_quick_filter(move |i| act(&|l| l.browse.quick = i));
    p.on_pick_kind(move |k| act(&|l| l.kind(k as usize)));
    p.on_pick_by(move |b| act(&|l| { l.leave(); l.here.by = b; l.browse.text.clear(); l.browse.quick = 0 }));
    p.on_pick_sort(move |s| act(&|l| { l.here.sort = s; l.here.picked = None }));
    p.on_pick_span(move |s| act(&|l| l.here.span = s as usize));
    p.on_pick_used_sort(move |s| act(&|l| l.here.used_sort = s));
    p.on_pick_used_tab(move |t| act(&|l| { l.here.used_tab = t; l.here.opens = false; l.here.picked = None }));
    p.on_pick_open_tab(move |t| act(&|l| { l.leave(); (l.here.open_tab, l.here.sort, l.here.picked) = (t, 0, None) }));
    p.on_pick_period(move |i| act(&|l| { l.here.within = 2 - (i.clamp(0, 2) as usize); l.here.picked = None }));
    p.on_pick_find_state(move |s| act(&|l| { if l.here.page != FINDS { l.go(FINDS); l.here.kind = None } l.here.state = s }));
    p.on_research_action(move |action, n| act(&|l| l.research_action(&action, n)));
    p.on_search(move |s| act(&|l| l.search(&s)));
    p.on_clear(move || act(&|l| l.search("")));
    p.on_move_row(move |n| act(&|l| l.step(n)));
    p.on_pick(move |i| act(&|l| l.pick(i as u32)));
    p.on_press(move |i| act(&|l| l.press(i as u32)));
    p.on_read(move |i| act(&|l| l.read(i as u32)));
    p.on_act(move |a| act(&|l| l.act(&a)));
    p.on_link(move |s| act(&|l| l.link(&s)));
    p.on_chat(move |c| act(&|l| l.by_chat(&c)));
    p.on_ask_again(move |s| act(&|l| { l.leave(); l.here.filters = Default::default(); l.here.filter = None; l.here.kind = None; l.search(&s) }));
    p.on_scrolled(move |n| if let Some(l) = library() { if let Ok(mut l) = l.try_borrow_mut() { l.top = l.tops().iter().rposition(|t| t.part <= n).unwrap_or(0) as i32; if let Some(ui) = l.ui.upgrade() { ui.global::<Page>().set_top_on(l.top) } } });
    p.on_back(move || act(&|l| l.go_back()));
    p.on_ahead(move || act(&|l| l.go_ahead()));
    p.on_take_fresh(move || act(&|l| l.take()));
    let base = ui.as_weak();
    p.on_focus_base(move || {
        if let Some(ui) = base.upgrade().filter(|ui| ui.get_library()) { ui.invoke_focus_map() }
    });
    p.on_to_map(move || act(&|l| l.map()));
    if !pairs::bare() { turn::watch() }
    if let Some(file) = pairs::asked() { pairs::run(ui, file) }
    let u = ui.as_weak();
    ui.on_library_tab(move |on| if let Some(u) = u.upgrade() { switch(&u, on) });
    if data::local() {
        if let Some(l)=library() {l.borrow_mut().trouble="Looking for documents…".into()}
        return
    }
    if !ONLY_LOOK.load(Relaxed) { if let Some(l) = library() { l.borrow().behind.start(slint::TimerMode::Repeated, Duration::from_secs(60), || {
        let Some(l) = library() else { return };
        let old = l.try_borrow().is_ok_and(|b| !b.reading && b.stamp != data::stamp() && b.ui.upgrade().is_some_and(|u| !u.get_library() && u.window().is_visible() && !u.window().is_minimized()));
        if old { read() }
    }) } }
    read();
}

/// Shows the Library, or the map. The tabs use it, and so does starting the program with either one's name.
pub fn switch(ui: &Main, library: bool) {
    if library { return open(None) }
    if let Some(l) = self::library() { l.borrow_mut().close_named() }
    ui.set_library(false);
    ui.set_roadmap(false);
    ui.invoke_focus_map();
    ui.window().request_redraw();
}

/// Looks for what he types. While one search runs, only the newest of those waiting is kept.
fn finder(ui: &Main) -> Sender<(Arc<Books>, String)> {
    let (tx, rx) = channel::<(Arc<Books>, String)>();
    let u = ui.as_weak();
    std::thread::Builder::new().name("library search".into()).spawn(move || {
        let mut index = find::Index::default();
        loop {
            let mut ask = match rx.recv_timeout(Duration::from_secs(2)) {
                Ok(ask) => ask,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    index = find::Index::default();
                    let Ok(ask) = rx.recv() else { break };
                    ask
                }
                Err(_) => break,
            };
            while let Ok(a) = rx.try_recv() { ask = a }
            let (b, q) = ask;
            let t = std::time::Instant::now();
            find::find(&mut index, &b, &q, |f| {
                if std::env::var_os("PC_MAP_TIMING").is_some() { crate::save::note(&format!("library search: {} found in {:.1} ms{}", f.hits.len(), t.elapsed().as_secs_f32() * 1e3, if f.done { ", words inside too" } else { ", by name" })) }
                let b = b.clone();
                let _ = u.upgrade_in_event_loop(move |ui| {
                    let Some(l) = library() else { return };
                    let mut l = l.borrow_mut();
                    // For an older list of pieces, or for words he has typed over since.
                    if !Arc::ptr_eq(&b, &l.desk.books) || l.looking.as_ref() != Some(&f.asked) { return }
                    if !f.trouble.is_empty() { l.note = (format!("The words inside couldn't be searched, so these are by name only: {}.", f.trouble), true) }
                    l.found = f;
                    SEARCH.fetch_add(1, Relaxed);
                    l.show();
                    ui.window().request_redraw();
                });
            });
        }
    }).expect("a thread");
    tx
}

/// Finds the line in each file that has his words, for the rows that show.
fn liner(ui: &Main) -> Sender<Line> {
    let (tx, rx) = channel::<Line>();
    let u = ui.as_weak();
    std::thread::Builder::new().name("library lines".into()).spawn(move || {
        for a in rx {
            if a.search != SEARCH.load(Relaxed) { continue }
            let said = (if data::local() {scan::checked(&a.path,&a.sha)} else {crate::thumbs::words(&a.path, 400_000).filter(|_| data::as_checked(&a.path, &a.sha))}).and_then(|t| find::line(&t, &a.title, &a.words)).unwrap_or_default();
            let _ = u.upgrade_in_event_loop(move |_| {
                let lines = library().and_then(|l| l.try_borrow().ok().and_then(|l| l.lines.clone()));
                if let Some(l) = lines.filter(|_| a.search == SEARCH.load(Relaxed)) { l.inside.arrive(a.row, a.piece, said) }
            });
        }
    }).expect("a thread");
    tx
}

fn library() -> Option<Rc<RefCell<Library>>> { LIBRARY.with_borrow(Clone::clone) }

fn with(f: &dyn Fn(&mut Library)) {
    let Some(l) = library() else { return };
    // A list being filled can ask for something while the page is still being shown. It's asked again after.
    let Ok(mut l) = l.try_borrow_mut() else { return };
    l.note = Default::default();
    f(&mut l);
    l.show();
}

/// What the map asks for: a report by its place, or what a chat read.
#[derive(Clone)]
pub enum Ask { Piece(String), Chat(String), Project(String), Return }

/// Whether the Library has something for a card on the map.
pub const NO_MATCH: &str = "No matching item is available in the Library.";

fn linkable(q: &data::Piece) -> bool { !q.hidden() && !q.gone && !q.shut() && !q.can_open }

pub(crate) fn map_logo(n:&Node)->i32 {
    if n.hidden {return -1}
    let Some(path)=n.artwork().and_then(|s|s.lines().next()) else {return -1};
    let Some(lib)=library() else {return -1};
    lib.try_borrow().map_or(-1,|l|l.logos.of(Path::new(path)))
}

pub fn knows(n: &Node) -> Option<Ask> {
    if n.hidden || n.gone { return None }
    let l = library()?;
    let l = l.try_borrow().ok()?;
    if n.what == What::Project { return l.project(&n.name).map(|_|Ask::Project(n.name.clone())) }
    if data::named(&l.desk.books.names, &n.id).is_some() { return Some(Ask::Chat(n.id.to_string())) }
    if !matches!(n.what, What::File | What::Page | What::Tool) { return None }
    let p = n.path.as_deref()?.lines().next()?;
    l.by_path(Path::new(p)).filter(|i|linkable(l.desk.piece(*i))).map(|_| Ask::Piece(p.into()))
}

impl Library {
    /// Asks the map again which chats may be named, and says whether anything changed. A chat with a card goes by the card and
    /// all it's in. One without goes by the file, but only beside a map that was read, and is as new as it can be.
    fn rename(&mut self) -> bool {
        let b = self.desk.books.clone();
        let shut: Vec<bool> = {
            let a = self.app.borrow();
            let sure = a.saved.is_none() && !a.trust.no_records && !a.trust.no_privacy && !a.trust.keep_saved && crate::window::stale_at().is_none();
            b.names.keys().map(|c| match a.tree.find(key(c)).filter(|i| *a.tree.nodes[*i as usize].id == **c) { Some(i) => !crate::depth::allowed(&a.tree, i), None => !sure }).collect()
        };
        let same = Arc::ptr_eq(&b, &self.names_for);
        if same && shut == self.shut { return false }
        let names: HashMap<String, String> = b.names.iter().zip(&shut).map(|((c, n), s)| (c.clone(), if *s { data::HIDDEN.into() } else { n.clone() })).collect();
        // The pages he isn't on have it too, and so can what a thread is about to say.
        if self.names.keys().any(|c| data::named(&self.names, c).is_some() && data::named(&names, c).is_none()) {
            self.unname();
        }
        (self.names, self.shut, self.names_for) = (Rc::new(names), shut, b);
        true
    }

    /// Takes every chat's name off all the pages, and nothing else, so he stays where he is: his row, how far down he is, an
    /// open menu, and what he's typing. The page he's on gets its names again right after, without the ones that went.
    fn unname(&mut self) {
        // What a thread was about to say can have the name in it. A report on its way is asked for again.
        self.hidden += 1;
        (self.asked, self.note) = (None, Default::default());
        let Some(ui) = self.ui.upgrade() else { return };
        let p = ui.global::<Page>();
        p.set_note("".into());
        p.set_who(Default::default()); p.set_openers(Default::default()); p.set_trail(Default::default());
        p.set_made_in("".into()); p.set_last_open_by("".into()); p.set_has_chat(false);
        // The list he's looking at is made again if a row in it changes. On another page it's the last one's, and a report's
        // row says who opened it.
        if !self.here.listing() {
            p.set_list_name("".into());
            if self.lines.as_ref().is_some_and(|l| matches!(l.rows, Rows::Opened(..))) { p.set_list(Default::default()); self.lines = None }
        }
    }

    fn project(&self, name: &str) -> Option<i32> {
        let name=name.trim().to_lowercase();
        if name.is_empty() { return None }
        let mut ids=self.desk.books.projects.iter().enumerate().filter(|(_,s)|s.trim().to_lowercase()==name);
        let (id,_)=ids.next()?;
        if ids.next().is_some() { return None }
        self.desk.books.pieces.iter().any(|q|q.project as usize==id && linkable(q)).then_some(id as i32)
    }

    fn from_map(&mut self, ask:Ask) -> bool {
        let mut h = Here { page:LIST, state:-1, by:self.by(), linked:true, ..Default::default() };
        match ask {
            Ask::Return => return true,
            Ask::Project(name) => {
                let Some(id)=self.project(&name) else { return false };
                h.by=1;
                h.filters.change(PROJECT,id);
            }
            Ask::Chat(id) => {
                self.rename();
                if data::named(&self.names,&id).is_none() { return false }
                h.chat=Some(id);
            }
            Ask::Piece(path) => {
                let Some(i)=self.by_path(Path::new(&path)) else { return false };
                let q=self.desk.piece(i);
                if !linkable(q) || q.kept_back(self.desk.books.made,self.desk.now).is_some() { return false }
                h.page=READ;
                h.picked=Some(q.id);
            }
        }
        // One boundary for this visit. It is never saved as a map or a Library page.
        self.leave();
        if let Some(last)=self.back.last_mut() {last.return_map=true}
        self.here=h;
        self.top=0;
        self.show();
        if self.here.page==LIST && self.ids.is_empty() {
            if let Some(mut was)=self.back.pop() { was.return_map=false; self.here=was }
            self.show();
            return false
        }
        true
    }
}

/// Shows the Library, at what was asked for if there's something.
pub fn open(ask: Option<Ask>) {
    let Some(l) = library() else { return };
    let Some(ui) = l.borrow().ui.upgrade() else { return };
    let t = std::time::Instant::now();
    let stale=l.borrow().desk.books.local.as_ref().is_some_and(|s|!s.current());
    if stale { folders_changed(&ui); }
    {
        let mut l = l.borrow_mut();
        if !matches!(ask,Some(Ask::Return)) { l.tiles(); }
        if !ui.get_library() { l.since = std::time::Instant::now() }
        // What was drawn before he went to the map isn't shown again once it's closed.
        if data::closed() { l.clear(UNCHECKED.into()); }
        if l.newer.is_some() { l.take() }
        if let Some(ask)=ask {
            let returning=matches!(ask,Ask::Return);
            if !l.from_map(ask) {
                l.app.borrow_mut().steer.said=Some((NO_MATCH.into(),true));
                crate::app::show(&ui,&l.app.borrow());
                ui.window().request_redraw();
                return
            }
            if !returning { ui.global::<Page>().set_panel(true); }
        }
        // Only while it shows: the file is looked at every few seconds, and read again when it's newer.
        l.timer.start(slint::TimerMode::Repeated, Duration::from_secs(4), || {
            let Some(l) = library() else { return };
            let Ok(b) = l.try_borrow() else { return };
            let Some(ui) = b.ui.upgrade() else { return };
            if !ui.get_library() || ui.get_roadmap() { b.timer.stop(); return }
            // A window that isn't up has nobody to show it to, but it may come back with the Library still on it.
            if !ui.window().is_visible() { return }
            drop(b);
            refresh(&l, &ui);
        });
        l.show();
    }
    ui.set_library(true);
    ui.set_roadmap(false);
    ui.invoke_focus_map();
    if data::local() || data::stamp() != l.borrow().stamp { read() } else { relog(&l) }
    if std::env::var_os("PC_MAP_TIMING").is_some() { crate::save::note(&format!("library ready to draw in {:.1} ms", t.elapsed().as_secs_f32() * 1e3)) }
}

/// The map has read something new, or couldn't. Every chat's name here goes by its cards too, so one the map just hid leaves
/// the page at once, and nothing waits for a click.
pub(crate) fn heard(ui: &Main) {
    if ui.get_roadmap() { return crate::roadmap::heard() }
    if !ui.get_library() { return }
    let Some(l) = library() else { return };
    // The page is being made right now. The next look finds it.
    let Ok(mut l) = l.try_borrow_mut() else { return };
    if l.rename() { l.show(); ui.window().request_redraw() }
}

/// A closing marker is decisive even if a database read is in progress. Don't spend a
/// second timer interval waiting to get through the reader's single-flight check.
fn refresh(l: &Rc<RefCell<Library>>, ui: &Main) {
    heard(ui);
    if data::local() {
        let changed=l.borrow().desk.books.local.as_ref().is_some_and(|s| !s.current());
        if changed { folders_changed(ui); }
        return
    }
    let now = data::stamp();
    if now.is_none() && data::closed() {
        let mut b = l.borrow_mut();
        if b.clear(UNCHECKED.into()) { b.show(); ui.window().request_redraw() }
        return
    }
    let b = l.borrow();
    let same = b.stamp == now && (now.is_some() || b.desk.books.pieces.is_empty());
    drop(b);
    if !same { l.borrow().covers.reset(None); read() } else { relog(l) }
}

/// Reads only the log of opens, when only that is newer. It goes straight in: nothing he's reading moves. The names in it
/// are for the data that shows, so when that isn't the newest, the whole read brings both.
fn relog(l: &Rc<RefCell<Library>>) {
    let (ui, stamp) = {
        let mut b = l.borrow_mut();
        let now = loans::stamp();
        if b.reading || b.lending || b.newer.is_some() || b.desk.books.pieces.is_empty() || b.loaned == now && !b.log.again() { return }
        (b.loaned, b.lending) = (now, true);
        (b.ui.clone(), b.stamp)
    };
    std::thread::Builder::new().name("library opens".into()).spawn(move || {
        let log = Arc::new(loans::read());
        let still = data::stamp() == stamp;
        let _ = ui.upgrade_in_event_loop(move |ui| {
            let Some(l) = library() else { return };
            let mut l = l.borrow_mut();
            l.lending = false;
            if !still || data::closed() || l.stamp != stamp || l.reading || l.newer.is_some() { return }
            // Still no good, and it already says so.
            if log.again() && l.log.again() && log.late == l.log.late { return }
            l.log = log;
            if ui.get_library() && !ui.get_roadmap() && l.here.reports() { l.show(); ui.window().request_redraw() }
        });
    }).expect("a thread");
}

/// Whether this click is the second of a pair. A pair is used up, so a third click starts again.
fn second(last: &mut Option<(u32, i32)>, i: u32, at: i32, soon: u32) -> bool {
    let pair = last.take().is_some_and(|(was, then)| was == i && at.wrapping_sub(then) as u32 <= soon);
    if !pair { *last = Some((i, at)) }
    pair
}

/// Draws the Library once where nobody sees it, so his first click finds its words measured and its page made. That took
/// a third of a second. It waits until the map is still.
fn warm() {
    slint::Timer::single_shot(Duration::from_millis(900), || {
        let Some(l) = library() else { return };
        let Ok(b) = l.try_borrow() else { return };
        let Some(ui) = b.ui.upgrade() else { return };
        if ui.get_library() || !b.trouble.is_empty() { return }
        let w = ui.window();
        if !w.is_visible() || w.is_minimized() || b.app.borrow().active() { return warm() }
        drop(b);
        let t = std::time::Instant::now();
        { let mut l = l.borrow_mut(); l.tiles(); l.show(); }
        ui.set_library(true);
        let drawn = ui.window().take_snapshot();
        ui.set_library(false);
        if std::env::var_os("PC_MAP_TIMING").is_some() { crate::save::note(&format!("library drawn ahead in {:.0} ms, {}", t.elapsed().as_secs_f32() * 1e3, drawn.is_ok())) }
    });
}

/// The window's own size, before each frame: the shelves are filled to fit it.
pub fn sized(ui: &Main) {
    if !ui.get_library() || ui.get_roadmap() { return }
    let Some(l) = library() else { return };
    let Ok(mut l) = l.try_borrow_mut() else { return };
    let (s, k) = (ui.window().size(), ui.window().scale_factor());
    let now = (s.width as f32 / k, s.height as f32 / k);
    if l.size != now { l.size = now; l.show(); ui.window().request_redraw() }
}

/// Whether there's something to show, or a reason there isn't. A test waits for it.
pub fn ready() -> bool { pairs::asked().is_none() && settled() }
fn settled() -> bool { library().is_some_and(|l| { let l = l.borrow(); !l.reading && !l.lending && l.asked.is_none() && l.looking.as_ref().is_none_or(|q| l.found.done && *q == l.found.asked) }) }

/// Every key comes here while the Library shows. True if it was used.
pub fn key_down(ui: &Main, k: &str, ctrl: bool, alt: bool) -> bool {
    use slint::platform::Key;
    let is = |key: Key| k == SharedString::from(key).as_str();
    let low = k.to_ascii_lowercase();
    if ctrl && low == "1" { with(&|l| l.map()); return true }
    if ctrl && low == "2" { open(None); return true }
    if !ui.get_library() || ui.get_roadmap() { return false }
    let p = ui.global::<Page>();
    let typing = p.get_typing() || p.get_narrow_focus();
    let page = p.get_page();
    // Enter and Space first reach the focused control. A shortcut the
    // overlay leaves unused must not activate the page underneath it.
    if p.get_covered() && !is(Key::Escape) && !is(Key::Tab) {
        if ctrl && matches!(low.as_str(), "f" | "k") {
            p.set_drawer(false); p.set_floating(false);
            p.set_side_menu(0); p.set_filters_open(false); p.set_sorting_open(false); p.set_period_open(false);
            p.set_actions_open(false); p.set_keys_open(false);
        } else {
            if p.get_narrow_focus() { return false }
            if !ctrl && !alt {
                match low.as_str() {
                    "?" if p.get_keys_open() => p.set_keys_open(false),
                    "b" if p.get_drawer() => p.set_drawer(false),
                    "d" if p.get_floating() => p.set_floating(false),
                    "a" if p.get_actions_open() => p.set_actions_open(false),
                    "a" if p.get_floating() && p.get_has_book() && !p.get_book().private => p.set_actions_open(true),
                    "f" | "t" if p.get_filters_open() || p.get_sorting_open() => {
                        p.set_sorting_open(low == "t" && !p.get_sorting_open());
                        p.set_filters_open(low == "f" && !p.get_filters_open());
                    }
                    _ => {}
                }
            }
            return true
        }
    }
    if ctrl && (low == "f" || low == "k") || !typing && k == "/" {
        // With nothing to search there's no box.
        if !p.get_trouble().is_empty() { return true }
        if page == READ { with(&|l| l.go_back()) }
        p.set_focus_n(p.get_focus_n() + 1);
        return true
    }
    if alt && is(Key::LeftArrow) { with(&|l| l.go_back()); return true }
    if alt && is(Key::RightArrow) { p.invoke_ahead(); return true }
    // The rest of what goes with Ctrl or Alt is for the words he's in: copy, paste, and select all.
    if ctrl || alt || is(Key::Tab) { return false }
    if is(Key::F5) || data::local() && !typing && low=="r" { read(); return true }
    let list = page == LIST || page == USED;
    let listing = page == LIST || p.get_reports();
    if is(Key::Escape) {
        if p.get_filters_open() || p.get_sorting_open() || p.get_period_open() || p.get_keys_open() || p.get_actions_open() || p.get_side_menu() != 0 {
            p.set_filters_open(false);
            p.set_sorting_open(false);
            p.set_period_open(false);
            p.set_keys_open(false);
            p.set_actions_open(false);
            p.set_side_menu(0);
            return true;
        }
        if p.get_drawer() { p.set_drawer(false); return true }
        if p.get_floating() { p.set_floating(false); return true }
        if p.get_narrow_focus() { ui.invoke_focus_map(); p.invoke_narrow("".into()) } else if typing { ui.invoke_focus_map(); if !p.get_typed().is_empty() { with(&|l| l.search("")) } } else { with(&|l| l.go_back()) }
        return true
    }
    if p.get_narrow_focus() { return false }
    let pics = page == LIST && p.get_pictures();
    if pics && !typing && (is(Key::LeftArrow) || is(Key::RightArrow)) {
        let by = if is(Key::RightArrow) { 1 } else { -1 };
        with(&|l| l.step(by));
        return true;
    }
    if page == RESEARCH && (is(Key::DownArrow) || is(Key::UpArrow)) {
        p.invoke_research_action("step".into(), if is(Key::DownArrow) { 1 } else { -1 });
        return true
    }
    if list && (is(Key::DownArrow) || is(Key::UpArrow)) {
        let stride = if pics { p.get_grid_across().max(1) } else { 1 };
        let by = if is(Key::DownArrow) { stride } else { -stride };
        with(&|l| l.step(by));
        return true;
    }
    if list && (is(Key::PageDown) || is(Key::PageUp)) {
        let stride = if listing { p.get_page_capacity().max(1) } else { 12 };
        let by = if is(Key::PageDown) { stride } else { -stride };
        with(&|l| l.step(by));
        if listing && !pics { p.set_page_jump(p.get_page_jump().wrapping_add(1)); }
        return true;
    }
    if page == RESEARCH && is(Key::Return) { p.invoke_research_action("report".into(), 0); return true }
    if is(Key::Return) { with(&|l| if l.here.page != READ { l.act("read") }); return true }
    if typing { return false }
    if page == READ {
        let by = if is(Key::PageDown) || k == " " { 0.9 } else if is(Key::PageUp) { -0.9 } else if is(Key::DownArrow) { 0.1 } else if is(Key::UpArrow) { -0.1 } else if is(Key::Home) { -1e6 } else if is(Key::End) { 1e6 } else { 0. };
        if by != 0. { p.set_turn_by(by); p.set_turn_n(p.get_turn_n() + 1); return true }
    }
    if is(Key::Backspace) { with(&|l| l.go_back()); return true }
    match low.as_str() {
        "?" => p.set_keys_open(!p.get_keys_open()),
        "b" | "d" if page == READ => {
            let panel = if low == "b" { 1 } else { 2 };
            p.set_reader_panel(if p.get_reader_panel() == panel { 0 } else { panel });
        }
        "b" if ui.get_side() <= 0. => p.set_drawer(!p.get_drawer()),
        "b" => p.set_folded(!p.get_folded()),
        "v" if page == LIST => p.invoke_view(!p.get_pictures()),
        "d" if listing => p.invoke_toggle_panel(),
        "f" if listing => { p.set_sorting_open(false); p.set_filters_open(!p.get_filters_open()); }
        "t" if listing => { p.set_filters_open(false); p.set_sorting_open(!p.get_sorting_open()); }
        "a" if listing && p.get_has_book() && !p.get_book().private => {
            p.set_panel(true);
            p.set_floating(p.get_compact());
            p.set_actions_open(true);
        }
        "1" | "2" | "3" if listing && !p.get_book().private => { p.set_panel(true); p.set_floating(p.get_compact()); p.set_detail(if data::local() && low!="1" {2} else {i32::from(low.as_bytes()[0] - b'1')}); }
        "u" if !data::local() && (page == LIST || page == READ) => with(&|l| l.act("who")),
        "j" | "k" if page == RESEARCH => p.invoke_research_action("step".into(), if low == "j" { 1 } else { -1 }),
        "j" => with(&|l| if l.here.page == READ { l.act("next") } else { l.step(1) }),
        "k" => with(&|l| if l.here.page != READ { l.step(-1) }),
        "r" => with(&|l| l.take()),
        "o" => with(&|l| l.act("open")), "m" => with(&|l| l.act("map")), "c" => with(&|l| l.act("chat")), "p" => with(&|l| l.act("path")), "s" => with(&|l| l.act("folder")),
        // These two are the map's own.
        "n" | "w" => { with(&|l| l.map()); return false }
        _ => return false,
    }
    true
}

/// Withdraw old rows immediately, even when a previous scan is still working.
pub fn folders_changed(ui:&Main) {
    if !data::local() { return }
    scan::invalidate();
    if let Some(l) = library() {
        let mut l=l.borrow_mut();
        if !l.clear("Looking for documents…".into()) { l.wipe(true); }
        l.here.page=LIST;
        l.show();
    }
    data::local_images(Default::default());
    data::looked_at(Default::default());
    if ui.get_library() && !ui.get_roadmap() {read()}
}

fn read() {
    let Some(l) = library() else { return };
    let (ui, generation) = {
        let mut l = l.borrow_mut();
        if std::mem::replace(&mut l.reading, true) { return }
        if data::local() {
            scan::invalidate();
            l.note=Default::default();
            l.show();
        }
        l.stamp = data::stamp();
        l.loaned = loans::stamp();
        (l.ui.clone(), l.closed_generation)
    };
    let epoch=scan::generation();
    let roots=data::local().then(crate::folders::roots);
    let started=std::thread::Builder::new().name("library".into()).spawn(move || {
        // At the usual rank: he may be waiting for it, and behind a busy PC's other work it took 14 s in place of one.
        let t = std::time::Instant::now();
        let got = match roots {
            Some(roots)=>scan::read(roots,crate::load::now(),epoch),
            None=>data::read(crate::load::now()),
        }.map(Arc::new);
        let all = got.as_ref().ok().cloned();
        if std::env::var_os("PC_MAP_TIMING").is_some() { if let Ok(b) = &got { crate::save::note(&format!("library read {} pieces in {:.0} ms", b.pieces.len(), t.elapsed().as_secs_f32() * 1e3)) } }
        let _ = ui.upgrade_in_event_loop(move |ui| {
            let Some(l) = library() else { return };
            let mut l = l.borrow_mut();
            l.reading = false;
            if l.closed_generation != generation || data::local() && epoch != scan::generation() {
                drop(l);
                if !data::closed() && (!data::local() || ui.get_library() && !ui.get_roadmap()) { read() }
                return
            }
            // It can be closed after the read was done and before this ran.
            let got = if data::closed() { Err("unchecked".into()) } else { got };
            match got {
                Ok(b) => {
                    if let Some(local)=&b.local {
                        if !local.current() {
                            drop(l);
                            folders_changed(&ui);
                            return
                        }
                        data::local_images(local.images.clone());
                        data::looked_at(b.pictures.clone());
                        l.wipe(true);
                        l.laid=(0,0,0,0);
                    }
                    let first = b.local.is_some() || l.desk.books.pieces.is_empty();
                    // What's hidden now doesn't wait for him to ask for the newer data.
                    let first = first || l.named.is_some() || hides(&l.desk.books, &b).0 || lost(&l.here, &l.desk.books, &b);
                    l.covers.reset(None);
                    l.newer = Some(b);
                    // Somebody reading isn't moved. Behind the map, or with nothing here yet, it goes straight in.
                    let just = l.since.elapsed() < Duration::from_millis(1500);
                    if first || just || !ui.get_library() { l.take() }
                    if !data::local() && !ui.get_library() && !ONLY_LOOK.load(Relaxed) { warm() }
                }
                // Whatever stopped it, nothing read before stays up: nobody can say what's private now. The next look tries again,
                // whether the file has changed or not, and the next good read brings it all back.
                Err(e) => {
                    let say: String = match e.as_str() {
                        _ if data::local() => e.clone(),
                        "unchecked" => UNCHECKED.into(),
                        "none" => format!("There's nothing to show yet. The search index writes the Library's file as it scans, and it isn't there:\n{}\n\nIt shows here as soon as it is.", data::file().display()),
                        data::BROKEN => "The Library's file is damaged, so nothing in it shows. It comes back by itself once the file is made again.".into(),
                        e => format!("The Library's file can't be read right now, so nothing in it shows: {e}.\nIt comes back by itself."),
                    };
                    if !l.clear(say) && !data::local() { return }
                    if data::local() {
                        l.here.page=LIST;
                        data::local_images(Default::default());
                        data::looked_at(Default::default());
                    }
                }
            }
            if ui.get_library() && !ui.get_roadmap() { l.show(); ui.window().request_redraw() }
        });
        if data::local() {return}
        // Each file is held against the version somebody cleared now, so the first search doesn't wait for it.
        for q in all.iter().flat_map(|b| &b.pieces).filter(|q| !q.shut() && !q.gone) { data::still_checked(Path::new(&q.path), &q.sha); }
    });
    if started.is_err() {
        let mut l=l.borrow_mut();
        l.reading=false;
        l.clear("Couldn’t start the Library scan. Try Refresh.".into());
        l.show();
    }
}

/// Names as they're compared: a project has its own card on the map under nearly the same name.
fn same(s: &str) -> String { s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect() }

impl Library {
    /// Puts what's newer on the page. He stays where he was.
    /// Takes everything off, and says why. False when there was nothing up and the reason is the same: nothing to draw.
    fn clear(&mut self, say: String) -> bool {
        self.named = None;
        self.stamp = None;
        if self.desk.books.pieces.is_empty() && self.newer.is_none() && self.trouble == say { return false }
        self.closed_generation = self.closed_generation.wrapping_add(1);
        self.log = Default::default();
        (self.desk, self.newer) = (Rc::new(Desk { books: Default::default(), tiles: vec![], now: crate::load::now() }), None);
        (self.opened, self.asked, self.lines, self.looking, self.found, self.ids) = (None, None, None, None, Default::default(), vec![]);
        self.wipe(true);
        (self.here, self.back, self.ahead) = (Here { state: -1, ..Default::default() }, vec![], vec![]);
        (self.note, self.trouble) = (Default::default(), say);
        if std::env::var_os("PC_MAP_TIMING").is_some() { crate::save::note("library cleared") }
        true
    }

    fn take(&mut self) {
        let Some(b) = self.newer.take() else { return };
        self.close_named();
        self.trouble = if let Some(local)=&b.local {
            if !b.pieces.is_empty() {String::new()}
            else if local.roots.is_empty() {"Choose a folder to search Markdown, text, and saved web pages on this PC.".into()}
            else if local.missed>0 || local.limited {format!("No readable documents found. {}",local.status())}
            else {"No Markdown, text, or saved web pages found. Try another folder.".into()}
        } else if b.pieces.is_empty() { "The Library's file has nothing in it yet.".into() } else { String::new() };
        let old = self.desk.books.clone();
        let shown = self.here.picked;
        let why = shown.filter(|_| self.here.page == READ).and_then(|id| closed(id, &b));
        self.kept = self.opened.take().filter(|_| self.here.page == READ).map(|o| (o.id, o.blocks));
        SEARCH.fetch_add(1, Relaxed);
        for h in self.back.iter_mut().chain(&mut self.ahead).chain([&mut self.here]) {
            h.renew(&old, &b);
            if b.local.is_some() && !matches!(h.page,LIST|READ) {h.page=LIST}
        }
        // The list he came from, for going to the next one in it.
        self.ids = self.ids.iter().filter_map(|i| b.at.get(&old.pieces.get(*i as usize)?.id).copied()).collect();
        if hides(&old, &b).1 { self.wipe(shown.is_none_or(|id| b.at.get(&id).is_none_or(|i| b.pieces[*i as usize].shut()))) }
        self.log = b.loans.clone();
        self.desk = Rc::new(Desk { books: b, tiles: vec![], now: crate::load::now() });
        (self.opened, self.asked, self.lines, self.looking, self.found) = (None, None, None, None, Default::default());
        (self.tops, self.topped) = Default::default();
        self.covers.reset(self.stamp.map(|stamp|(self.desk.books.clone(),stamp)));
        self.shots.again(); self.small.again();
        self.pressed = None;
        if let Some(w) = why { self.note = (w.into(), false) }
        self.tiles();
    }

    /// Takes every name off the page, the pages he isn't on too: they're all made again when they're shown. The report that's
    /// open keeps its place unless it's the one that has to go.
    fn wipe(&mut self, open_too: bool) {
        self.hidden += 1;
        self.covers.reset(None);
        self.note = Default::default();
        let Some(ui) = self.ui.upgrade() else { return };
        let p = ui.global::<Page>();
        p.set_full("".into());
        research::clear(&p);
        p.set_columns(Default::default()); p.set_finds_decide(Default::default()); p.set_finds_in(Default::default()); p.set_finds_down(Default::default()); p.set_all_finds(Default::default());
        p.set_list(Default::default()); p.set_list_count("".into()); p.set_list_name("".into()); p.set_places(Default::default()); p.set_all_places(Default::default());
        self.browse.text.clear(); p.set_narrowed(Default::default()); p.set_navigation(Default::default()); p.set_options(Default::default()); p.set_chips(Default::default()); p.set_total(Default::default());
        p.set_who(Default::default()); p.set_like(Default::default()); p.set_beside(Default::default()); p.set_beside_name("".into()); p.set_made_in("".into()); p.set_marks(Default::default());
        p.set_used(Default::default()); p.set_used_name("".into()); p.set_starts(Default::default()); p.set_never(Default::default()); p.set_last_open(Default::default()); p.set_last_open_by("".into()); p.set_lost(Default::default()); p.set_trail(Default::default());
        p.set_filter_kinds(Default::default()); p.set_filter_activity(Default::default()); p.set_filter_scope(Default::default()); p.set_filter_unread(Default::default());
        p.set_activity_count("".into()); p.set_activity_noun("".into()); p.set_activity_starts("".into()); p.set_activity_last("".into());
        p.set_days(Default::default()); p.set_day_labels(Default::default());
        p.set_openers(Default::default()); p.set_openers_more("".into()); p.set_open_count("".into()); p.set_open_last("".into()); p.set_open_days(Default::default()); p.set_list_note("".into());
        if !open_too { return }
        p.set_has_path(false); p.set_can_read(false);
        self.kept = None;
        self.laid = (0, 0, 0, 0);
        p.set_has_book(false); p.set_has_chat(false); p.set_book(Default::default()); p.set_picked(-1); p.set_picked_id(-1);
        p.set_parts(Default::default()); p.set_tops(Default::default()); p.set_shots(Default::default()); p.set_said(Default::default()); p.set_facts(Default::default()); p.set_page_trouble("".into()); p.set_used_line("".into());
        // The page for reading isn't left up with nothing on it.
        if p.get_page() == READ { p.set_page(self.here.page) }
    }

    /// Each project's colour and logo are the map's.
    fn tiles(&mut self) {
        let a = self.app.borrow();
        let known: HashMap<String, (f32, Option<std::sync::Arc<str>>)> = a.tree.nodes.iter().filter(|n| !n.hidden && !n.gone && n.what == What::Project).map(|n| (same(&n.name), (n.hue, n.logo.clone()))).collect();
        let b = self.desk.books.clone();
        let tiles = b.projects.iter().map(|p| {
            let map = known.get(&same(p));
            let c = match map { Some(m) => crate::look::lch(0.76, 0.14, m.0), None => crate::look::rgb(0x87888d) };
            let logo = map.and_then(|m| m.1.as_deref()).and_then(|l| l.lines().map(Path::new).find(|p| p.is_file())).map_or(-1, |l| self.logos.of(l));
            Tile { letter: p.chars().find(|c| c.is_alphanumeric()).map_or("?".into(), |c| c.to_uppercase().collect::<String>().into()), tint: slint::Color::from_rgb_u8(c[0], c[1], c[2]), logo }
        }).collect();
        self.desk = Rc::new(Desk { books: b, tiles, now: crate::load::now() });
    }

    fn by_path(&self, p: &Path) -> Option<u32> {
        let k = |s: &str| s.replace('\\', "/").to_lowercase();
        let p = k(&p.to_string_lossy());
        if p.trim().is_empty() { return None }
        self.desk.books.pieces.iter().position(|q| k(&q.path) == p).map(|i| i as u32)
    }

    fn close_named(&mut self) {
        let Some(id) = self.named.take() else { return };
        self.opened = None;
        self.asked = None;
        self.wipe(true);
        if self.here.page == READ && self.here.picked == Some(id) {
            self.here.page = LIST;
        }
    }

    fn save_scroll(&mut self) {
        if let Some(ui) = self.ui.upgrade() {
            let p = ui.global::<Page>();
            self.here.list_y = p.get_list_y().round() as i32;
            self.here.grid_y = p.get_grid_y().round() as i32;
        }
    }
    fn restore_scroll(&self) {
        if let Some(ui) = self.ui.upgrade() {
            let p = ui.global::<Page>();
            p.set_list_y(self.here.list_y as f32);
            p.set_grid_y(self.here.grid_y as f32);
        }
    }
    fn leave(&mut self) {
        self.save_scroll();
        // Going back must never repeat a request to open a name-only item.
        if !(self.here.page == READ && self.named.is_some()) && self.back.last() != Some(&self.here) { self.back.push(self.here.clone()) }
        if self.back.len() > 100 { self.back.remove(0); }
        self.ahead.clear();
    }
    fn go_back(&mut self) {
        self.save_scroll();
        match self.back.pop() {
            Some(mut h) if h.return_map => { h.return_map = false; self.here = h; self.restore_scroll(); self.map() }
            Some(h) => { let was = std::mem::replace(&mut self.here, h); if self.named.is_none() { self.ahead.push(was) } self.restore_scroll(); }
            None if self.here.page != LIST || !self.here.typed.is_empty() || self.here.filter.is_some() => { self.here = Here { page: LIST, state: -1, by: self.here.by, ..Default::default() }; self.restore_scroll(); }
            None => {}
        }
    }
    fn go_ahead(&mut self) {
        self.save_scroll();
        if let Some(h) = self.ahead.pop() {
            let was = std::mem::replace(&mut self.here, h);
            self.back.push(was);
            self.restore_scroll();
        }
    }
    fn map(&mut self) { self.close_named(); if let Some(ui) = self.ui.upgrade() { ui.set_library(false); ui.set_roadmap(false); ui.invoke_focus_map(); ui.window().request_redraw() } }

    fn go(&mut self, n: i32) {
        if !(SHELVES..=RESEARCH).contains(&n) || data::local() && !matches!(n, LIST|READ) {
            self.note = ("That Library page is unavailable.".into(), true);
            return
        }
        if self.here.page == n && !self.here.reports() { return }
        self.leave();
        if n == RESEARCH {
            self.here = Here { page: n, by: self.here.by, state: -1, ..Default::default() };
            return
        }
        self.here.page = n;
        self.here.opens = false;
        if n != LIST { self.here.filters = Default::default(); self.here.linked = false; }
        if n == SHELVES || n == USED || n == FINDS { (self.here.typed, self.here.filter, self.here.chat) = (String::new(), None, None) }
    }
    fn kind(&mut self, k: usize) {
        if self.here.page > LIST && !matches!(self.here.page, USED | FINDS) { self.leave(); self.here.page = LIST }
        // Who opened what is about reports. Any other kind has the whole table.
        if k != 0 { self.here.opens = false }
        self.here.kind = Some(k.min(ALL));
        self.here.picked = None;
    }
    fn place(&mut self, what: i32, id: i32) {
        if data::local() && (what==GO && id!=LIST || matches!(what, MISSES|ASIDE|ACTIVITY|SCOPE|NEW)) {return}
        match what {
            FOLD => return self.browse.fold(self.by(), id),
            TODAY | MISSES => {
                self.leave();
                self.here = Here { page: if what == MISSES { USED } else { LIST }, by: self.here.by, state: -1, used_tab: if what == MISSES { 2 } else { 0 }, filter: (what == TODAY).then_some((TODAY, 0)), ..Default::default() };
                return
            }
            GO if id == LIST => { self.browse.text.clear(); self.browse.quick=0; self.leave(); self.here = Here {page:LIST,by:self.here.by,state:-1,..Default::default()}; return }
            GO if id == FINDS => { self.go(FINDS); self.here.kind = None; self.here.state = 1; return }
            GO if id == USED => { self.browse.text.clear(); self.browse.quick = 0; self.leave(); self.here = Here { page: USED, opens: true, kind: Some(0), by: self.here.by, state: -1, ..Default::default() }; return }
            GO => return self.go(id),
            KIND => return self.kind(id as usize),
            RESET => {
                self.leave();
                self.browse.text.clear();
                self.browse.quick=0;
                self.here.filters = Default::default();
                self.here.filter = None;
                self.here.kind = None;
                self.here.opens = false;
                self.here.picked = None;
                self.here.chat = None;
                return
            }
            SUBJECT | PROJECT | MONTH | ACTIVITY | SCOPE if self.here.reports() || !matches!(self.here.page, SHELVES | USED) => {
                self.leave();
                let h = &mut self.here;
                // Private ones are only counted, and the list is where that is.
                if !h.reports() || what == SCOPE && id == 4 { if h.page == USED { h.sort = 0 } h.page = LIST }
                if h.filter == Some((ASIDE, 2)) && matches!(what, SUBJECT | PROJECT | MONTH) {
                    h.filters.change(SCOPE, 4);
                }
                if matches!(h.filter, Some((ASIDE, _))) { h.filter = None }
                if let Some(f @ (SUBJECT | PROJECT | MONTH, _)) = h.filter { h.filters.change(f.0, f.1); h.filter = None }
                h.filters.change(what, id);
                if what == SCOPE && h.filters.scope == 4 { h.linked = false; h.chat = None; h.typed.clear(); h.filter = None; h.kind = None; }
                h.picked = None;
                return
            }
            NEW => { self.note = ("Nothing about these shows until somebody has read them.".into(), false); return }
            _ => {}
        }
        self.leave();
        // A second click on a line takes it off again, where its list is what he's looking at.
        self.here.filter = (self.here.filter != Some((what, id)) || !matches!(self.here.page, LIST | USED)).then_some((what, id));
        self.here.picked = None;
        // Private and off-shelf lists span every kind unless a search or chat scope is active.
        if what == ASIDE && self.here.page != USED && self.here.typed.trim().is_empty() && self.here.chat.is_none() {
            self.here.filters = Default::default();
            self.here.kind = None;
        } else if self.here.page == SHELVES && self.here.kind.is_none() {
            // The shelves show one kind, so what one of them opens is of that kind too.
            self.here.kind = Some(0);
        }
        if self.here.page != USED { self.here.page = LIST }
    }
    fn search(&mut self, s: &str) {
        if self.here.page == RESEARCH { self.here.research.query = s.into(); return }
        if s.trim().is_empty() == self.here.typed.trim().is_empty() && s == self.here.typed && self.here.page == LIST { return }
        // One step back for a whole search, not one for each letter.
        if self.here.page == LIST && self.here.typed.is_empty() && !s.trim().is_empty() { self.leave() }
        if self.here.page != LIST && self.here.page != USED && !s.trim().is_empty() {
            self.leave();
            self.here.page = LIST;
            self.here.filter = None;
        }
        // A private piece is never found, so a search from their list is for the rest.
        if self.here.filter == Some((ASIDE, 2)) && !s.trim().is_empty() { (self.here.filter, self.here.kind) = (None, None) }
        if self.here.filters.scope==4 && !s.trim().is_empty() { self.here.filters=Default::default(); }
        self.here.typed = s.into();
        self.here.chat = None;
        self.here.sort = 0;
        self.here.picked = None;
        if s.trim().is_empty() && self.here.page == LIST && self.here.filter.is_none() && self.here.kind.is_none() && self.here.filters==Filters::default() && self.back.last().is_some_and(|h|h.typed.is_empty()) { self.go_back() }
    }
    fn by_chat(&mut self, id: &str) {
        if data::named(&self.names, id).is_none() { self.note = ("The records don't name that chat, so what it used isn't shown.".into(), false); return }
        self.leave();
        if self.here.reports() { self.here.sort = 0 }
        self.here.filters=Default::default();
        (self.here.page, self.here.chat) = (LIST, Some(id.into()));
        (self.here.typed, self.here.filter, self.here.picked, self.here.kind) = (String::new(), None, None, None);
    }
    fn pick(&mut self, i: u32) { self.here.picked = self.desk.books.pieces.get(i as usize).map(|p| p.id) }
    /// A click on a row picks it, and a second one soon after opens it. Slint's own count starts again whenever Windows
    /// says the pointer left, which it does between two clicks that nothing moved for, so it's counted here, by piece. The
    /// time is when he clicked, not when a busy PC got to it.
    fn press(&mut self, i: u32) {
        // SAFETY: both only return a number.
        let (at, soon) = unsafe { (windows::Win32::UI::WindowsAndMessaging::GetMessageTime(), windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime()) };
        if self.desk.books.pieces.get(i as usize).is_some_and(|p| p.can_open || p.gone) || second(&mut self.pressed, i, at, soon) { self.read(i) } else { self.pick(i) }
    }
    fn read(&mut self, i: u32) {
        let Some(p) = self.desk.books.pieces.get(i as usize) else { return };
        if p.gone { self.note = (data::GONE.into(), false); return }
        let id = p.id;
        if p.can_open {
            self.close_named();
            // A preview already on its way must not replace the checked text.
            self.hidden += 1;
            self.opened = None;
            self.asked = None;
            self.named = Some(id);
        } else if let Some(note) = p.kept_back(self.desk.books.made, self.desk.now) {
            let to = Here::listed(p, self.here.by);
            // What was read of it before, or wasn't, is asked for again.
            if self.opened.as_ref().is_some_and(|o| o.id == id && !o.kept_back) { self.opened = None }
            if self.here.page == LIST || self.here.page == USED { self.here.picked = Some(id) } else { self.leave(); self.here = to }
            self.note = (note, false);
            return
        }
        if self.here.page == READ && self.here.picked == Some(id) { return }
        if self.opened.as_ref().is_some_and(|o| o.id == id && o.kept_back) { self.opened = None }
        if self.here.listing() && self.ids.contains(&i) { self.here.picked = Some(id) }
        self.leave();
        (self.here.page, self.here.picked) = (READ, Some(id));
        self.top = 0;
    }
    fn step(&mut self, by: i32) {
        let ids = &self.ids;
        if ids.is_empty() { return }
        let at = self.at().and_then(|p| ids.iter().position(|i| *i == p));
        let to = at.map_or(0, |a| (a as i32 + by).clamp(0, ids.len() as i32 - 1));
        self.pick(self.ids[to as usize]);
    }
    /// Grouped by project while the file's subjects can't be trusted.
    fn by(&self) -> i32 { if self.here.by == 0 && !self.desk.books.sorted { 1 } else { self.here.by } }
    fn at(&self) -> Option<u32> { self.desk.books.at.get(&self.here.picked?).copied() }

    /// The card on the map that's nearest to a piece: itself, the chat that made it, or its project.
    fn spot(&self, i: u32) -> Option<u32> {
        let p = self.desk.piece(i);
        if !linkable(p) { return None }
        let a = self.app.borrow();
        let k = |s: &str| s.replace('\\', "/").to_lowercase();
        let path = k(&p.path);
        let t = &a.tree;
        t.nodes.iter().position(|n| !n.hidden && !n.gone && !path.is_empty() && matches!(n.what, What::Page | What::File | What::Tool) && n.path.as_deref().is_some_and(|q| q.lines().next().is_some_and(|q| k(q) == path))).map(|i| i as u32)
            .or_else(|| data::named(&self.names, &p.made_in).and_then(|_| t.find(key(&p.made_in))).filter(|i| { let n=&t.nodes[*i as usize]; !n.hidden && !n.gone && n.id.as_ref()==p.made_in.as_str() }))
            .or_else(|| {
                let name = self.desk.books.projects.get(p.project as usize)?.trim().to_lowercase();
                if name.is_empty() { return None }
                let mut hits = t.nodes.iter().enumerate().filter(|(_,n)| !n.hidden && !n.gone && n.what==What::Project && n.name.trim().to_lowercase()==name);
                let (i,_)=hits.next()?;
                hits.next().is_none().then_some(i as u32)
            })
    }

    /// Opens, shows, or copies the real thing, on a thread. The page says how it went.
    fn outside(&mut self, a: Act, id: &str, what: What, name: &str, path: Option<&str>) {
        let mut t = Tree::default();
        let i = t.add(NONE, id, what, Kind::File, name.into(), 0.);
        t.nodes[i as usize].path = path.map(Into::into);
        let (n, ui, hidden) = (t.nodes[i as usize].clone(), self.ui.clone(), self.hidden);
        if ONLY_LOOK.load(Relaxed) { self.note = (format!("Would do: {a:?} {}", path.unwrap_or(id)), false); return }
        std::thread::Builder::new().name("open library item".into()).spawn(move || { crate::pictures::begin(); said(&ui, hidden, open::act(a, &n)) }).expect("a thread");
    }

    fn act(&mut self, a: &str) {
        let Some(i) = self.at() else { return };
        let p = self.desk.piece(i);
        if p.private && !matches!(a, "read" | "who") { return }
        if matches!(a, "open" | "folder" | "path") {
            if let Some(why) = p.kept_back(self.desk.books.made, self.desk.now) { self.note = (why, false); return }
            if !data::clear_now(p) { self.note = ("It can't be opened from here right now.".into(), false); return }
        }
        let (path, title, made, project, subject) = (p.path.clone(), p.title.clone(), p.made_in.clone(), p.project, p.subject);
        match a {
            "read" => self.read(i),
            "open" => self.outside(Act::Open, "piece", What::Page, &title, Some(&path)),
            "folder" => self.outside(Act::Show, "piece", What::Page, &title, Some(&path)),
            "path" => self.outside(Act::CopyPath, "piece", What::Page, &title, Some(&path)),
            "chat" => if let (true, Some(n)) = (made.starts_with("chat:"), data::named(&self.names, &made).map(str::to_owned)) { self.outside(Act::Open, &made, What::Chat, &n, None) },
            "map" => match self.spot(i) {
                Some(n) => { self.app.borrow_mut().go_to_library_source(n); let (ui, app) = (self.ui.upgrade(), self.app.clone()); if let Some(ui) = ui { crate::app::show(&ui, &app.borrow()) } self.map() }
                None => self.note = ("The map has no card for it, or for its project.".into(), true),
            },
            "who" => { self.leave(); self.here.used_tab = 0; self.here.opens = false; (self.here.page, self.here.typed, self.here.filter, self.here.chat) = (USED, String::new(), None, None) }
            "next" => {
                turn::again();
                let Some(at) = self.ids.iter().position(|k| *k == i) else { return };
                match self.ids.get(at + 1) { Some(n) => { let id = self.desk.piece(*n).id; self.here.picked = Some(id); self.top = 0 } None => self.note = ("That was the last one.".into(), false) }
            }
            "subject" => { self.leave(); (self.here.page, self.here.filter, self.here.typed, self.here.chat, self.here.kind) = (LIST, Some(if self.desk.books.sorted { (SUBJECT, subject as i32) } else { (PROJECT, project as i32) }), String::new(), None, None) }
            _ => { let _ = project; }
        }
    }

    fn link(&mut self, s: &str) {
        if s.starts_with("http://") || s.starts_with("https://") {
            if data::local() { self.note=("Web links are unavailable in offline reading.".into(),false); return }
            if !page::on_the_web(s) { self.note = (ELSEWHERE.into(), false); return }
            if ONLY_LOOK.load(Relaxed) { self.note = (format!("Would open {s}"), false); return }
            let (s, ui, hidden) = (s.to_owned(), self.ui.clone(), self.hidden);
            std::thread::Builder::new().name("open link".into()).spawn(move || said(&ui, hidden, open::web(&s))).expect("a thread");
            return
        }
        let Some(i) = self.at() else { return };
        // Only a report that may show right now opens from a link. For anything else there's one sentence, whether it's hidden,
        // never listed, or gone: the file leaves out where a hidden one is, so the Library can't tell which, and doesn't hint at it.
        match page::local(Path::new(&self.desk.piece(i).path), s).and_then(|p| self.by_path(&p)).filter(|i| data::clear_now(self.desk.piece(*i))) {
            Some(i) => self.read(i),
            None => self.note = (ELSEWHERE.into(), false),
        }
    }

    /// Reads the picked piece's file and its uses, once, off the window's thread.
    fn fetch(&mut self) {
        let Some(i) = self.at() else { return };
        let p = self.desk.piece(i);
        if self.opened.as_ref().is_some_and(|o| o.id == p.id) || self.asked == Some(p.id) { return }
        self.asked = Some(p.id);
        let named = p.can_open && self.named == Some(p.id) && self.here.page == READ;
        let (private, made, back) = (p.private, self.desk.books.made, p.kept_back(self.desk.books.made, self.desk.now));
        let (id, sha, hidden, path, title, ui, now) = (p.id, p.sha.clone(), self.hidden, PathBuf::from(&p.path), p.title.clone(), self.ui.clone(), self.desk.now);
        std::thread::Builder::new().name("read page".into()).spawn(move || {
            crate::pictures::begin();
            let before = named.then(data::stamp);
            let mut kept_back = back.is_some() && !named;
            let (mut blocks, trouble) = if named {
                match data::open_named(id, made) {
                    Ok(b) => (b, String::new()),
                    Err(e) => { kept_back = true; (vec![], e) }
                }
            } else if let Some(s) = back { (vec![], s) } else if data::local() {
                match scan::checked(&path,&sha) {
                    Some(text) => (page::parts(&path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase(), &text, &path), String::new()),
                    None => {kept_back=true; (vec![], "File changed or unavailable. Refresh the Library.".into())}
                }
            } else { match page::open(&path) { Ok(_) if data::closed() || !data::as_checked(&path, &sha) => { kept_back = true; (vec![], data::newer(made, now)) } Ok(b) => (b, String::new()), Err(e) => (vec![], e) } };
            // Its own first heading is its title. Without one, it gets the one it's known by.
            if !blocks.is_empty() && !matches!(blocks[0], Block::Head(1, _)) { blocks.insert(0, Block::Head(1, page::Words { md: page::safe(&title), plain: title })) }
            let ratios: Vec<(PathBuf, f32)> = blocks.iter().filter_map(|b| if let Block::Picture(p, _) = b { crate::pictures::size(p).map(|(w, h)| (p.clone(), w as f32 / h as f32)) } else { None }).collect();
            let mut uses = data::uses(id, now).unwrap_or_default();
            if private { uses = Default::default() }
            let _ = ui.upgrade_in_event_loop(move |ui| {
                if data::closed() { if let Some(l) = library() { l.borrow_mut().asked = None } return read() }
                let Some(l) = library() else { return };
                let mut l = l.borrow_mut();
                // It was asked for before something was hidden, and this may be what that was.
                if l.hidden != hidden { return }
                if before.is_some_and(|stamp| stamp != data::stamp()) {
                    l.close_named();
                    drop(l);
                    return read()
                }
                if l.asked == Some(id) { l.asked = None }
                // He may have moved on while it was read.
                if l.here.picked != Some(id) { return }
                if named && kept_back {
                    // A failed click stays on its list. There is no blank reader or forward entry.
                    l.go_back();
                    l.close_named();
                    l.note = (trouble, false);
                    l.show();
                    ui.window().request_redraw();
                    return
                }
                l.shots.measured(ratios);
                l.laid = (0, 0, 0, 0);
                let was = l.kept.take().filter(|k| k.0 == id && l.here.page == READ);
                let p = ui.global::<Page>();
                let to = was.and_then(|k| place(&k.1, &blocks, p.get_top_part().max(0) as usize));
                l.opened = Some(Opened { id, kept_back, blocks: Rc::new(blocks), trouble, uses });
                l.show();
                if let Some((n, same)) = to { p.set_keep_part(n as i32); p.set_keep_off(if same { p.get_top_off() } else { 0. }); p.set_keep_n(p.get_keep_n() + 1) }
                ui.window().request_redraw();
            });
        }).expect("a thread");
    }

    fn tops(&self) -> Vec<Top> {
        let Some(o) = &self.opened else { return vec![] };
        o.blocks.iter().enumerate().filter_map(|(i, b)| match b { Block::Head(l @ 1..=3, w) => Some(Top { name: w.plain.as_str().into(), part: i as i32, level: (*l as i32 - 2).max(0) }), _ => None }).collect()
    }

    /// The kind that counts now: the shelves are for research, and everything else is for all of it, until he picks one.
    fn kind_now(&self) -> usize { self.here.kind.unwrap_or(if self.here.page == SHELVES { 0 } else { ALL }) }

    fn show(&mut self) {
        let Some(ui) = self.ui.upgrade() else { return };
        self.rename();
        let p = ui.global::<Page>();
        if self.named.is_some() && (self.here.page != READ || self.here.picked != self.named) { self.close_named() }
        // A report turns the search box off, and one that's off never lets go of the keys. So it lets go first.
        if self.here.page == READ && p.get_typing() { ui.invoke_focus_map() }
        if p.get_page() != self.here.page || p.get_typed() != self.here.typed.as_str() { p.set_full("".into()) }
        p.set_trouble(self.trouble.as_str().into());
        let (line, warning) = if self.trouble.is_empty() {
            index_line(&self.newer.as_ref().unwrap_or(&self.desk.books).steps, crate::load::now())
        } else { ("Index status unknown".into(), true) };
        let now = crate::load::now();
        let steps = &self.newer.as_ref().unwrap_or(&self.desk.books).steps;
        let check = |name: &str| steps.iter().find(|s|s.name==name && s.ran>=data::midnight(now,0) && s.ran<=now && s.waiting==0 && s.fault.is_empty());
        p.set_checked(match (check("scanned"),check("indexed")) {
            (Some(scan),Some(index)) if !warning && scan.ran<=index.ran => slint::format!("Checked at {}", crate::load::clock(scan.ran)),
            _ => Default::default(),
        });
        p.set_index_line(line.into());
        p.set_index_warning(warning);
        let fault = self.newer.as_ref().unwrap_or(&self.desk.books).steps.iter()
            .filter(|s| matches!(s.name.as_str(), "indexed" | "scanned") && !s.fault.is_empty())
            .min_by_key(|s| s.name != "indexed");
        p.set_index_fault(fault.map_or_else(Default::default, |s| s.fault.as_str().into()));
        if data::local() {
            let source=self.desk.books.local.as_ref();
            let bad=source.is_some_and(|s|s.missed!=0 || s.limited);
            let status=if self.reading {"Scanning folders…".into()} else {source.map_or_else(|| "Choose a folder".to_owned(),scan::Local::status)};
            p.set_index_line(status.as_str().into());
            p.set_index_fault(status.into());
            p.set_checked(if self.reading || bad || self.desk.books.pieces.is_empty(){Default::default()}else{slint::format!("Checked at {}",crate::load::clock(self.desk.books.made))});
            p.set_index_warning(bad || source.is_none() && !self.reading);
            p.set_scanning(self.reading);
        }
        p.set_can_back(!self.back.is_empty());
        p.set_can_ahead(!self.ahead.is_empty());
        p.set_note(self.note.0.as_str().into());
        p.set_note_bad(self.note.1);
        p.set_fresh(if self.newer.is_some() { "There's something newer. Show it".into() } else { "".into() });
        if !self.trouble.is_empty() {
            if self.desk.books.local.is_some() && self.desk.books.pieces.is_empty() {
                p.set_total("0".into());
            }
            p.set_page(self.here.page);
            return
        }
        if self.size.0 == 0. { let (s, k) = (ui.window().size(), ui.window().scale_factor()); self.size = (s.width as f32 / k, s.height as f32 / k) }
        let d = self.desk.clone();
        let b = &d.books;
        let h = self.here.clone();
        let kind = self.kind_now();
        let query = if h.page == RESEARCH { &h.research.query } else { &h.typed };
        if p.get_typed() != query.as_str() { p.set_typed(query.as_str().into()) }

        // Which pieces are in what he's looking at, before and after what's picked at the side.
        let searching = !h.typed.trim().is_empty();
        let of_kind = |i: &u32| kind == ALL || d.piece(*i).kind == kind;
        let mut said: HashMap<u32, SharedString> = HashMap::new();
        // What a chat used shows only while the file names it.
        let names = self.names.clone();
        let chat = h.chat.as_ref().map(|c| data::named(&names, c));
        let mut ids: Vec<u32> = if let Some(c) = &h.chat {
            let mut v = if chat == Some(None) { vec![] } else { data::read_by(c).unwrap_or_default() };
            v.sort_by_key(|x| std::cmp::Reverse(x.2));
            v.into_iter().filter_map(|(id, n, last)| {
                let i = *b.at.get(&id)?;
                let how = [("Opened", "Opened"), ("Came up in a search", "in a search"), ("Shown by a hook", "by a hook"), ("Loaded when it started", "when it started"), ("Run", "run")];
                let mut v: Vec<String> = vec![];
                for (k, n) in n.iter().enumerate().filter(|x| *x.1 > 0) { let w = if v.is_empty() { how[k].0 } else { how[k].1 }; v.push(if k == LOADED { w.into() } else { format!("{w} {}{}", if b.counted { "" } else { "at least " }, times(*n)) }) }
                said.insert(i, if d.piece(i).private { format!("{}.", v.join(", ")) } else { format!("{}. Last {}.", v.join(", "), since(last, d.now)) }.into());
                Some(i)
            }).collect()
        } else if searching {
            if self.looking.as_deref() != Some(&h.typed) { self.looking = Some(h.typed.clone()); let _ = self.finder.send((b.clone(), h.typed.clone())); }
            // What was there stays until there's something newer.
            self.found.hits.clone()
        } else {
            // Old copies and logs have a line of their own at the side. How often things are used is about all of them.
            let off = h.filter.map_or(0, |f| if f.0 == ASIDE { f.1 } else { 0 });
            (0..b.pieces.len() as u32).filter(|i| {
                let q = d.piece(*i);
                if h.page == LIST && off == 0 && !(h.kind.is_some() && h.filter.is_some_and(|(w, _)| matches!(w, SUBJECT | PROJECT | MONTH))) { h.filters.includes(q) }
                else if h.page == USED { true }
                else { place_of(q) == off }
            }).collect()
        };
        if !searching && self.looking.take().is_some() { self.found = Default::default(); SEARCH.fetch_add(1, Relaxed); }
        // Every number says how many there'd be after a click on it: a kind's are the ones in what's picked at the side, and a
        // line's at the side are the ones of the kind that's picked.
        if h.page == USED {
            ids.retain(|i| { let q = d.piece(*i); !q.private && (!q.gone || q.tally.is_some()) });
        }
        let reports = h.reports();
        if reports { ids.retain(|i| { let q = d.piece(*i); q.kind != 0 || self.opens_has(q) }) }
        if h.listing() {
            ids.retain(|i| h.filters.active(d.piece(*i)) && (h.filters.scope==0 || h.filters.includes(d.piece(*i))));
        }
        if h.linked { ids.retain(|i|linkable(d.piece(*i))) }
        let picked = |q: &data::Piece| h.filters.matches(q,0) && h.filter.is_none_or(|(w, id)| match w { SUBJECT => q.subject as i32 == id, PROJECT => q.project as i32 == id, MONTH => q.month == id, TODAY => q.date() >= data::midnight(d.now,0), _ => place_of(q) == id });
        let kinds: Vec<usize> = { let mut n = vec![0; ALL + 1]; for q in ids.iter().map(|i| d.piece(*i)).filter(|q| picked(q)) { n[q.kind] += 1; n[ALL] += 1 } n };
        ids.retain(of_kind);
        self.side(&p, &ids, &kinds, kind);
        ids.retain(|i| picked(d.piece(*i)));
        // They're the newest first already, and a search has them the best first.
        if !reports && (h.chat.is_none() || h.sort != 0) {
            match (searching, h.sort) {
                (false, 1) if b.local.is_some() => ids.sort_by_key(|i|d.piece(*i).date()),
                (_, 2) if b.local.is_some() => ids.sort_by_cached_key(|i|d.piece(*i).title.to_lowercase()),
                (_, 3) => ids.sort_by_key(|i|d.piece(*i).date()),
                (_, 4) => ids.sort_by_key(|i|std::cmp::Reverse(d.piece(*i).used().latest())),
                (true, 5) => ids.sort_by_cached_key(|i| d.piece(*i).title.to_lowercase()),
                (true, 0) | (false, 0) => {}
                (true, 1) => ids.sort_unstable(),
                (false, 2) => ids.sort_by_cached_key(|i| d.piece(*i).title.to_lowercase()),
                _ => ids.sort_by_key(|i| { let (u, less) = (d.piece(*i).used(), d.piece(*i).partial); (less, std::cmp::Reverse((u.meant(2) + u.total, u.n[1][2], u.latest())), *i) }),
            }
        }

        p.set_scope(match (h.chat.is_some(), searching, h.page, h.filter) {
            (true, ..) => "Used by this chat",
            (_, true, ..) => "Search matches",
            (_, _, USED, None) => "Includes off-shelf pieces",
            (_, _, _, Some((ASIDE, 1))) => "Set aside or gone",
            (_, _, _, Some((ASIDE, 2))) => "Private",
            (_, _, USED, _) => "In this group",
            _ => "On the shelves",
        }.into());
        p.set_by(self.by());
        p.set_sorted(b.sorted);
        p.set_sort(h.sort);
        p.set_searching(searching);
        // What a search from here goes through. From the shelves it's every kind, unless he picked one.
        let of = h.kind.unwrap_or(ALL);
        p.set_hint(if h.page > LIST || h.chat.is_some() || h.filter == Some((ASIDE, 2)) { "Search everything".into() } else { slint::format!("Search {}", if of == ALL { many(kinds[ALL] as i64, "piece", "pieces") } else { many(kinds[of] as i64, KINDS[of].2, &format!("{}s", KINDS[of].2)) }) });
        p.set_found(match &self.found.fixed { Some((_, w)) => slint::format!("{} for “{w}”", ids.len()), None => slint::format!("{} found", ids.len()) });
        p.set_kinds(list(KINDS.iter().map(|k| k.1).chain(["Everything"]).zip(&kinds).map(|(k, n)| slint::format!("{k} {n}")).collect()));
        p.set_kind(kind as i32);
        // Usage is about who opened it, so that's the tab beside it.
        if p.get_reports() != reports { p.set_reports(reports); p.set_detail(reports as i32) }
        match h.page {
            SHELVES => self.shelves(&p, &ids),
            LIST => {
                if self.at().is_none_or(|i| !ids.contains(&i)) { self.here.picked = ids.first().map(|i| d.piece(*i).id) }
                p.set_list_count(number(ids.len() as i64).into());
                let title = match h.filter {
                    _ if searching => "Search results",
                    Some((TODAY,_)) if b.local.is_some() => "Changed today",
                    Some((TODAY,_)) => "New today",
                    Some((ASIDE,2)) => "Private counts",
                    Some((ASIDE,_)) => "Set aside",
                    Some(_) => "Filtered items",
                    _ => "All items",
                };
                p.set_list_name(match chat { None => title.into(), Some(Some(n)) => slint::format!("What “{n}” had in front of it"), Some(None) => h.chat.as_ref().and_then(|c| data::called(&names, c)).unwrap_or(data::HIDDEN).into() });
                p.set_list_empty(if searching && !self.found.done { "Looking".into() } else if searching { slint::format!("Nothing here has “{}” in it{}.", h.typed.trim(), if kind != ALL || h.filter.is_some() { ", in the part that's picked" } else { "" }) } else if chat == Some(None) { "The records don't name that chat, so what it used isn't shown.".into() } else { "Nothing here.".into() });
                // The same rows stay as they are, so nothing blinks when something else on the page changes.
                let n = SEARCH.load(Relaxed);
                let same = self.lines.as_ref().is_some_and(|l| l.ids == ids && Rc::ptr_eq(&l.desk, &d) && matches!(&l.rows, Rows::Plain(w, k) if h.chat.is_none() && *w == self.found.words && (*k == n || w.is_empty())));
                if !same {
                    let rows = if h.chat.is_some() { Rows::Chat(ids.iter().map(|i| said[i].clone()).collect()) } else { Rows::Plain(self.found.words.clone(), n) };
                    let l = Rc::new(Lines { inside: Inside::new(self.liner.clone()), ..Lines::new(d.clone(), ids.clone(), rows) });
                    self.lines = Some(l.clone());
                    p.set_list(ModelRc::from(l));
                }
                p.set_row(self.at().and_then(|i| ids.iter().position(|k| *k == i)).map_or(-1, |r| r as i32));
                self.ids = ids;
            }
            USED if reports => self.opens(&p, ids),
            USED => self.used(&p, ids),
            ORDER => self.order(&p),
            FINDS => self.finds(&p),
            RESEARCH => self.here.research.show(&b, &p),
            _ => {}
        }
        // Next stays on the list he came from, and is about nothing when he came some other way.
        if h.page == READ && !self.back.last().is_some_and(Here::listing) { self.ids.clear() }
        self.picked(&p);
        // A report that isn't read yet leaves the page before it up for the moment that takes.
        if h.page != READ || self.opened.as_ref().is_some_and(|o| Some(o.id) == self.here.picked) { p.set_page(h.page) }
        if h.page != READ && !h.listing() { self.shots_rest() }
    }

    fn shots_rest(&self) { if self.here.page != SHELVES { self.shots.forget() } }

    /// The side: the pages, what it's about, whose it is, and when. Each says how many of what's in view it has.
    fn side(&self, p: &Page, ids: &[u32], kinds: &[usize], kind: usize) {
        let (d, h) = (&self.desk, &self.here);
        let line = |name: &str, what: i32, id: i32, count: usize, on: bool| Place { name: name.into(), what, id, count: count as i32, on, logo: -1, ..Default::default() };
        let head = |s: &str| line(s, 0, 0, 0, false);
        let page = if h.page == READ || h.page == LIST { SHELVES } else { h.page };
        let mut v = vec![];
        for (n, id) in [("The shelves", SHELVES), ("How often it's used", USED), ("How it's organized", ORDER), ("What we did with it", FINDS)] { let mut l = line(n, GO, id, 0, page == id && h.filter.is_none()); l.count = -1; v.push(l) }
        // In a wide window these are along the top.
        {
            v.push(head(if !h.typed.trim().is_empty() { "Kind in these results" }
                else if h.chat.is_some() { "Kind used by this chat" }
                else if h.page == USED && h.filter.is_none() { "Kind, including off shelf" }
                else if h.filter.is_some() { "Kind in this group" }
                else { "Kind on the shelves" }));
            for k in 0..=ALL { v.push(line(if k == ALL { "Everything" } else { KINDS[k].1 }, KIND, k as i32, kinds[k], k == kind)) }
        }
        let off = h.filter.map_or(0, |f| if f.0 == ASIDE { f.1 } else { 0 });
        let all = |of: &dyn Fn(&data::Piece) -> i32| { let mut n: HashMap<i32, usize> = HashMap::new(); for q in d.books.pieces.iter().filter(|q| (kind == ALL || q.kind == kind) && place_of(q) == 0) { *n.entry(of(q)).or_default() += 1 } let mut v: Vec<(i32, usize)> = n.into_iter().collect(); v.sort_by_key(|x| (std::cmp::Reverse(x.1), x.0)); v };
        // While what a search found or a chat used is listed, old copies and private ones are among them, so a line that only
        // those have comes after the rest. That way the lines add up to the whole.
        let few = !h.typed.trim().is_empty() || h.chat.is_some() || h.page == USED;
        // Private groups stay private. The legacy old-copies link goes back to the shelves.
        let shelves: Vec<u32> = if off == 1 && !few { (0..d.books.pieces.len() as u32).filter(|i| { let q = d.piece(*i); (kind == ALL || q.kind == kind) && (place_of(q)==0 || h.page==LIST && !q.private) }).collect() } else { vec![] };
        let from: &[u32] = if off == 1 && !few { &shelves } else { ids };
        let count = |w, of: &dyn Fn(&data::Piece) -> i32| { let mut n: HashMap<i32, usize> = HashMap::new(); for i in from.iter().filter(|i|h.filters.matches(d.piece(**i),w)) { *n.entry(of(d.piece(*i))).or_default() += 1 } n };
        let rest = |v: &mut Vec<(i32, usize)>, n: &HashMap<i32, usize>| if few || h.page==LIST { let mut more: Vec<(i32, usize)> = n.iter().map(|(i, n)| (*i, *n)).filter(|x| v.iter().all(|y| y.0 != x.0)).collect(); more.sort_unstable(); v.extend(more) };
        let on = |w: i32, i: i32| h.filters.groups.contains(&(w,i)) || h.filter == Some((w, i)) || w == SUBJECT && d.books.sorted && h.page == READ && self.at().is_some_and(|k| d.piece(k).subject as i32 == i);
        // They keep one order, so nothing at the side jumps while he types.
        if d.books.sorted { v.push(head("What it's about")) }
        let n = count(SUBJECT,&|q| q.subject as i32);
        let mut ss = all(&|q| q.subject as i32);
        rest(&mut ss, &n);
        ss.sort_by_key(|x| (d.books.subjects[x.0 as usize].is_empty(), d.books.subjects[x.0 as usize] == "Private"));
        for (i, _) in ss.into_iter().filter(|_| d.books.sorted) { let s = &d.books.subjects[i as usize]; v.push(line(if s.is_empty() { "Not sorted yet" } else { s }, SUBJECT, i, n.get(&i).copied().unwrap_or(0), on(SUBJECT, i))) }
        v.push(head("Project"));
        let n = count(PROJECT,&|q| q.project as i32);
        let mut ps = all(&|q| q.project as i32);
        rest(&mut ps, &n);
        ps.sort_by_key(|x| d.books.projects[x.0 as usize].is_empty());
        for (i, _) in ps {
            let (s, t) = (&d.books.projects[i as usize], &d.tiles[i as usize]);
            let mut l = line(if s.is_empty() { "No project" } else { s }, PROJECT, i, n.get(&i).copied().unwrap_or(0), on(PROJECT, i));
            (l.tile, l.letter, l.tint, l.logo) = (true, t.letter.clone(), t.tint, t.logo);
            v.push(l);
        }
        v.push(head("When"));
        let n = count(MONTH,&|q| q.month);
        let mut ms = all(&|q| q.month);
        rest(&mut ms, &n);
        ms.sort_by_key(|x| std::cmp::Reverse(x.0));
        for (m, _) in ms { v.push(line(&month_name(m, d.now), MONTH, m, n.get(&m).copied().unwrap_or(0), on(MONTH, m))) }
        // A search never finds a private one, so it counts none while he types.
        let there = |k: i32| d.books.pieces.iter().any(|q| place_of(q) == k);
        let n = |k: i32| if few { ids.iter().filter(|i| place_of(d.piece(**i)) == k).count() } else { d.books.pieces.iter().filter(|q| place_of(q) == k).count() };
        if there(1) || there(2) || d.books.unread > 0 { v.push(head("Off the shelves")) }
        if d.books.unread > 0 { v.push(line("New, not read yet", NEW, 0, d.books.unread as usize, false)) }
        if there(1) { v.push(line("Old copies, logs, and gone", ASIDE, 1, n(1), off == 1)) }
        if there(2) { v.push(line("Private", ASIDE, 2, n(2), off == 2)) }
        // Only what changed is made again, so the side doesn't blink or lose its place.
        let now = data::midnight(d.now, 0);
        let regular = || d.books.pieces.iter().filter(|q| !q.hidden());
        let nav_line = |name: &str, what: i32, id: i32, count: usize, on: bool| {
            let mut l = line(name, what, id, count, on);
            l.badge = number(count as i64).into();
            l
        };
        let mut nav = vec![
            nav_line("All items", GO, LIST, regular().count(), h.page <= READ && h.filter.is_none()),
            nav_line("New today", TODAY, 0, regular().filter(|q| q.date() >= now).count(), h.filter == Some((TODAY, 0))),
            nav_line("To decide", GO, FINDS, d.books.finds.iter().filter(|f| f.state == 1).count(), h.page == FINDS),
            nav_line("Usage", GO, USED, 0, h.page == USED && h.used_tab != 2),
            nav_line("Missed searches", MISSES, 0, d.books.lost[h.span].len(), h.page == USED && h.used_tab == 2),
            nav_line("Research", GO, RESEARCH, 0, h.page == RESEARCH),
        ];
        if d.books.local.is_some() { nav.truncate(2); nav[1].name="Changed today".into(); }
        p.set_total(number(regular().count() as i64).into());
        let menu = h.filters.menu(&v, d);
        put(p.get_options(), menu.options, |v| p.set_options(v));
        put(p.get_chips(), menu.active, |v| p.set_chips(v));
        put(p.get_filter_kinds(), menu.kinds, |v| p.set_filter_kinds(v));
        put(p.get_filter_activity(), menu.activity, |v| p.set_filter_activity(v));
        put(p.get_filter_scope(), menu.scope, |v| p.set_filter_scope(v));
        p.set_filter_unread(menu.unread.unwrap_or_default());
        put(p.get_navigation(), nav, |v| p.set_navigation(v));
        p.set_side_order(self.browse.order);
        p.set_quick(self.browse.quick);
        if p.get_narrowed()!=self.browse.text.as_str() {p.set_narrowed(self.browse.text.as_str().into())}
        let available: Vec<_> = from.iter().copied().filter(|i|h.filters.matches(d.piece(*i),self.by()+SUBJECT)).collect();
        let visible = self.browse.visible(d,self.by(),&available,&v,h.reports().then_some(&*self.log));
        put(p.get_places(),visible,|v|p.set_places(v));
        put(p.get_all_places(),v,|v|p.set_all_places(v));
    }

    /// Shelves side by side, each with one piece at its head. They're filled down to the window's foot.
    fn shelves(&mut self, p: &Page, ids: &[u32]) {
        let (d, by) = (self.desk.clone(), self.by());
        let of = |i: &u32| { let q = d.piece(*i); match by { 0 => q.subject as i32, 1 => q.project as i32, _ => q.month } };
        let mut groups: HashMap<i32, Vec<u32>> = HashMap::new();
        for i in ids { groups.entry(of(i)).or_default().push(*i) }
        // One with only private pieces has nothing to say here. It's at the side.
        let mut groups: Vec<(i32, Vec<u32>)> = groups.into_iter().filter(|g| g.1.iter().any(|i| !d.piece(*i).private)).collect();
        let nameless = |k: i32| match by { 0 => d.books.subjects[k as usize].is_empty(), 1 => d.books.projects[k as usize].is_empty(), _ => k == 0 };
        // What isn't sorted yet comes last, however much of it there is.
        groups.sort_by_key(|(k, v)| (nameless(*k), if by == 2 { -(*k as i64) } else { -(v.len() as i64) }, *k));
        let side = if self.size.0 >= 900. { 244. } else { 0. };
        let wide = self.size.0 - side;
        let room = wide - 28. - if wide > 1500. { 444. } else { 0. };
        let tall = self.size.1 - 62. - if side == 0. { 70. } else { 0. };
        let n = (((room + 14.) / 474.) as usize).clamp(1, 4).min(groups.len().max(1));
        // How tall a shelf is without its lines, and how many lines it could have. One with nothing to read has no lead.
        let top = |lead: Option<u32>| if lead.is_some() { 166. } else { 62. };
        let most = |g: &(i32, Vec<u32>, Option<u32>)| g.1.len() - g.2.is_some() as usize;
        let mut cols: Vec<(f32, Vec<(i32, Vec<u32>, Option<u32>)>)> = vec![(0., vec![]); n];
        for (k, v) in groups {
            let lead = self.lead(&v);
            let g = (k, v, lead);
            let c = cols.iter_mut().min_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
            c.0 += top(g.2) + 28. * most(&g).min(8) as f32;
            c.1.push(g);
        }
        self.top_of(cols.iter().flat_map(|c| &c.1).filter_map(|g| g.2).collect());
        let columns = cols.into_iter().map(|(_, gs)| {
            // Each gets four lines, and whatever room is left goes round, one line at a time.
            let mut rows: Vec<usize> = gs.iter().map(|g| most(g).min(4)).collect();
            let mut left = ((tall - 4. - gs.iter().map(|g| top(g.2)).sum::<f32>()) / 28.) as i32 - rows.iter().sum::<usize>() as i32;
            while left > 0 { let mut any = false; for (r, g) in rows.iter_mut().zip(&gs) { if left > 0 && *r < most(g) { *r += 1; left -= 1; any = true } } if !any { break } }
            Column { shelves: list(gs.into_iter().zip(rows).map(|((id, mut v, lead), rows)| self.shelf(id, &mut v, lead, rows)).collect()) }
        }).collect();
        p.set_columns(list(columns));
        // Finds: how many are in each state, and a few of the ones he'd ask about.
        let b = &d.books;
        let mut n = [0i32; 4];
        for f in &b.finds { n[f.state] += 1 }
        p.set_finds_n(list(n.to_vec()));
        // As many as there's room for, going by how many lines each one's words take. What one part leaves, the next one has.
        let mut room = self.size.1 - 62. - 14. - 230.;
        let mut some = |state: usize, share: f32| {
            let mut have = room * share;
            let v: Vec<Mark> = b.finds.iter().rev().filter(|f| f.state == state && b.at.get(&f.piece).is_none_or(|i| !d.piece(*i).hidden())).map(|f| self.mark(f, if state == 0 { &f.place } else { &f.why })).take_while(|m| {
                let tall = 14. + 19. * (m.t.chars().count() as f32 / 50.).ceil().clamp(1., 2.) + if m.sub.is_empty() { 0. } else { 16. * (m.sub.chars().count() as f32 / 58.).ceil().clamp(1., 2.) };
                have -= tall;
                if have >= 0. { room -= tall }
                have >= 0.
            }).collect();
            list(v)
        };
        p.set_finds_decide(some(1, 0.4));
        p.set_finds_in(some(0, 0.5));
        p.set_finds_down(some(3, 1.));
    }

    /// The one agents open most stands at a shelf's head, out of those with something to read. When a shelf has none, nothing does.
    /// One whose words or picture were asked for and didn't come, since its file changed after it was checked, isn't one of those.
    fn lead(&self, v: &[u32]) -> Option<u32> {
        let reads = |q: &data::Piece| !q.shut() && !q.gone && !q.sha.is_empty() && self.tops.get(&q.id).is_none_or(|t| !t.0.is_empty() || t.1.is_some());
        v.iter().copied().filter(|i| reads(self.desk.piece(*i))).enumerate().max_by_key(|(n, i)| { let q = self.desk.piece(*i); (q.used().meant(2) * 2 + q.finds[0] as u32 * 2 + (q.pictures > 0) as u32 * 3 + (!q.answer.is_empty()) as u32 * 2, std::cmp::Reverse(*n)) }).map(|x| x.1)
    }

    /// Reads the top of each of these on a thread, all at once, so the page changes once.
    fn top_of(&mut self, v: Vec<u32>) {
        let want: Vec<(i64, PathBuf, String)> = v.into_iter().map(|i| self.desk.piece(i)).filter(|q| !q.shut() && !q.gone).map(|q| (q.id, PathBuf::from(&q.path), q.sha.clone())).filter(|q| self.topped.insert(q.0)).collect();
        if want.is_empty() { return }
        let (ui, books) = (self.ui.clone(), self.desk.books.clone());
        std::thread::Builder::new().name("page previews".into()).spawn(move || {
            let got: Vec<_> = want.into_iter().map(|(id, p, sha)| { let t = crate::thumbs::words(&p, 60_000).filter(|_| data::as_checked(&p, &sha)).unwrap_or_default(); (id, (first_lines(&t), first_picture(&t, &p))) }).collect();
            let _ = ui.upgrade_in_event_loop(move |ui| {
                let Some(l) = library() else { return };
                let mut l = l.borrow_mut();
                if !Arc::ptr_eq(&books, &l.desk.books) { return }
                l.tops.extend(got);
                l.show();
                ui.window().request_redraw();
            });
        }).expect("a thread");
    }

    fn shelf(&self, id: i32, v: &mut Vec<u32>, lead: Option<u32>, rows: usize) -> Shelf {
        let d = &self.desk;
        // Only what isn't private has a line on the page he opens.
        let count = v.len() as i32;
        v.retain(|i| Some(*i) != lead && !d.piece(*i).hidden());
        let top = lead.and_then(|i| self.tops.get(&d.piece(i).id));
        let name = match self.by() { 0 => d.books.subjects[id as usize].clone(), 1 => d.books.projects[id as usize].clone(), _ => month_name(id, d.now) };
        Shelf {
            name: if !name.is_empty() { name.into() } else if self.by() == 0 { "Not sorted yet".into() } else { "No project".into() }, id, count, more: count as usize > rows.min(v.len()) + lead.is_some() as usize, lead: lead.map_or(crate::Book { n: -1, ..Default::default() }, |i| d.book(i, 2)),
            pic: top.and_then(|t| t.1.as_deref()).map_or(-1, |p| self.small.of(p)), page: top.map_or("".into(), |t| t.0.as_str().into()),
            rows: list(v.iter().take(rows).map(|i| d.book(*i, 2)).collect()),
        }
    }

    fn mark(&self, f: &data::Find, sub: &str) -> Mark {
        let i = self.desk.books.at.get(&f.piece).copied();
        Mark { t: brief(research::original(&f.text), if self.here.page == SHELVES { 110 } else { 400 }).into(), state: f.state as i32, note: "".into(), sub: sub.into(), piece: i.map_or(-1, |i| i as i32) }
    }

    fn finds(&self, p: &Page) {
        let d = &self.desk;
        p.set_find_state(self.here.state);
        let kind = self.kind_now();
        let mut counts = [0usize; ALL + 1];
        for f in d.books.finds.iter().filter(|f| self.here.state < 0 || f.state as i32 == self.here.state) {
            counts[ALL] += 1;
            if let Some(i) = d.books.at.get(&f.piece) { counts[d.piece(*i).kind] += 1; }
        }
        p.set_kinds(list(KINDS.iter().map(|k| k.1).chain(["Everything"]).zip(counts).map(|(k,n)| slint::format!("{k} {n}")).collect()));
        p.set_all_finds(list(d.books.finds.iter().rev().filter(|f| self.here.state < 0 || f.state as i32 == self.here.state)
            .filter(|f| kind == ALL || d.books.at.get(&f.piece).is_some_and(|i| d.piece(*i).kind == kind)).map(|f| {
            let i = d.books.at.get(&f.piece).copied();
            Mark { note: match (f.why.as_str(), f.place.as_str()) { ("", "") => STATES[f.state].1.into(), ("", w) => slint::format!("In {w}"), (w, _) => w.into() }, ..self.mark(f, &i.map_or(String::new(), |i| format!("From {}", d.piece(i).title))) }
        }).collect()));
    }

    /// Everything about the one that's picked.
    fn picked(&mut self, p: &Page) {
        let d = self.desk.clone();
        let Some(i) = self.at() else {
            p.set_picked(-1); p.set_picked_id(-1); p.set_has_book(false);
            p.set_book(Default::default()); p.set_who(Default::default()); p.set_days(Default::default());
            p.set_used_line("".into()); p.set_activity_count("".into()); p.set_activity_noun("".into());
            p.set_activity_starts("".into()); p.set_activity_last("".into()); p.set_day_labels(Default::default());
            p.set_openers(Default::default()); p.set_openers_more("".into()); p.set_open_count("".into()); p.set_open_last("".into()); p.set_open_days(Default::default());
            return
        };
        if p.get_picked() != i as i32 { p.set_has_book(false) }
        p.set_picked(i as i32);
        p.set_picked_id(d.piece(i).id as i32);
        self.fetch();
        let Some(o) = self.opened.as_ref().filter(|o| Some(o.id) == self.here.picked) else { return };
        let (q, now) = (d.piece(i), d.now);
        let mut b = d.book(i, 2);
        let words = if q.words > 0 { format!("   |   {}", many(q.words, "word", "words")) } else { String::new() };
        b.note = if q.private { if b.subject.is_empty() { "Private".into() } else { slint::format!("Private   |   {}", b.subject) } } else { slint::format!("{}{}   |   {}{words}{}", b.project, if b.subject.is_empty() { String::new() } else { format!("   |   {}", b.subject) }, b.when, match () { _ if !q.why.is_empty() && !q.shut() => format!("   |   {}", q.why), _ if q.private => String::new(), _ if q.gone => "   |   The file is gone".into(), _ if q.aside => "   |   Set aside".into(), _ => String::new() }) };
        p.set_book(b);
        p.set_has_book(true);
        p.set_can_read(!o.kept_back || q.can_open);
        p.set_has_path(!q.shut());
        p.set_has_chat(q.made_in.starts_with("chat:") && data::named(&self.names, &q.made_in).is_some());
        p.set_on_map(self.spot(i).is_some());
        p.set_used_line(self.used_line(q).into());
        // Its finds, the ones in use first.
        let mut f: Vec<&data::Find> = d.books.finds.iter().filter(|f| f.piece == q.id).collect();
        f.sort_by_key(|f| f.state);
        put(p.get_marks(), f.iter().map(|f| { let mut m = self.mark(f, [f.why.as_str(), f.place.as_str()].into_iter().find(|s| !s.is_empty()).unwrap_or("")); m.note = STATES[f.state].0.into(); m.piece = -1; m }).collect(), |v| p.set_marks(v));

        let page = if self.here.reports() { self.opens_detail(p); LIST } else { self.here.page };
        if page == LIST || page == READ {
            p.set_page_trouble(o.trouble.as_str().into());
            let n = o.blocks.len();
            // Beside a list there's the start of it, without its title, which is already above.
            let (from, to) = if page == READ { (0, n) } else if matches!(o.blocks.first(), Some(page::Block::Code(_))) { (0, 1) } else { (1.min(n), n.min(16)) };
            if std::mem::replace(&mut self.laid, (q.id, from, to, d.books.made)) != (q.id, from, to, d.books.made) { p.set_parts(ModelRc::new(Parts { blocks: o.blocks.clone(), from, to, pics: self.shots.clone() })) }
        }
        if page == LIST {
            let mut seen = std::collections::HashSet::new();
            let shots: Vec<i32> = o.blocks.iter().filter_map(|b| match b { Block::Picture(p, _) => Some(p), Block::Row { picture: Some(p), .. } => Some(p), _ => None }).filter(|p| seen.insert(p.to_path_buf())).take(4).map(|p| self.shots.of(p)).collect();
            put(p.get_shots(), shots, |v| p.set_shots(v));
            p.set_asked(self.here.typed.trim().into());
            let said = if self.found.words.is_empty() { vec![] } else { page::passages(&o.blocks, &self.found.words, 3) };
            put(p.get_said(), said.into_iter().map(|(h, s)| Said { head: h.into(), words: marked(&s, &self.found.words) }).collect(), |v| p.set_said(v));
        }
        if page == READ || page == LIST {
            put(p.get_tops(), self.tops(), |v| p.set_tops(v));
            p.set_top_on(self.top);
            p.set_made_in(if d.books.local.is_some() {Default::default()} else {data::written_by(&self.names, &q.made_in).into()});
            p.set_made_when(if q.made_in.is_empty() || q.written == 0 { "".into() } else { slint::format!("Written {}", moment(q.written)) });
            p.set_back_to(match self.back.last() { Some(b) if b.return_map => "Back to map".into(), Some(b) if b.page == LIST && !b.typed.is_empty() => slint::format!("Back to {}", b.typed.trim()), Some(b) if b.page == LIST => "Back to the list".into(), Some(b) if b.reports() => "Back to Usage".into(), Some(b) if b.page == USED => "Back to use".into(), Some(b) if b.page == READ => "Back".into(), _ => "Back to the shelves".into() });
            let near = |of: &dyn Fn(&data::Piece) -> bool, most: usize| { let mut v: Vec<u32> = (0..d.books.pieces.len() as u32).filter(|k| *k != i && of(d.piece(*k)) && !d.piece(*k).hidden() && place_of(d.piece(*k)) == 0).collect(); let n = v.len(); v.truncate(most); (n, v) };
            // As many as the window has room for under the list of headings.
            let room = ((self.size.1 - 62. - 32. - 30. * self.tops().len() as f32 - 120.) / 66.).max(0.) as usize;
            let (_, like) = if page == LIST {
                near(&|k| if d.books.sorted { k.subject == q.subject } else { k.project == q.project }, 3)
            } else {
                near(&|k| k.kind == q.kind && if d.books.sorted { k.subject == q.subject } else { k.project == q.project }, room.saturating_sub(3).min(6))
            };
            let (n, mine) = near(&|k| k.project == q.project && k.kind == q.kind, room.min(9) - like.len().min(room.min(9)));
            put(p.get_like(), like.into_iter().map(|k| d.book(k, 2)).collect(), |v| p.set_like(v));
            put(p.get_beside(), mine.into_iter().map(|k| d.book(k, 2)).collect(), |v| p.set_beside(v));
            p.set_beside_name(slint::format!("More from {}", d.project(q)));
            p.set_near_count(match q.kind { 0 => slint::format!("{} research", n + (place_of(q) == 0) as usize), k => many((n + (place_of(q) == 0) as usize) as i64, KINDS[k].2, &format!("{}s", KINDS[k].2)).into() });
            let mut facts = vec![("Kind", if d.books.local.is_some() {scan::LABELS[q.kind].to_owned()} else { let mut s = KINDS[q.kind].2.to_owned(); s[..1].make_ascii_uppercase(); s }), ("Last changed", when(q.date()))];
            // With neither, nobody counted them. A page with words and no pictures was counted.
            if q.words > 0 { facts.push(("Length", many(q.words, "word", "words"))) }
            if q.words > 0 || q.pictures > 0 { facts.push(("Pictures", number(q.pictures as i64))) }
            if q.copies > 1 { facts.push(("Copies on this PC", number(q.copies as i64))) }
            if !q.path.is_empty() { facts.push(("File", if d.books.local.is_some(){q.path.clone()}else{short(&q.path)})) }
            put(p.get_facts(), facts.into_iter().map(|(n, v)| Fact { name: n.into(), value: v.into() }).collect(), |v| p.set_facts(v));
        }
        if page == USED || page == LIST {
            let how = ["Opened", "Came up in a search", "Shown by a hook", "Loaded when it started", "Run"];
            put(p.get_who(), o.uses.by.iter().map(|u| {
                let mut note = vec![];
                if u.times > 1 && u.how != LOADED { note.push(format!("{}{}", if d.books.counted { "" } else { "at least " }, times(u.times))) }
                if !u.tool.is_empty() { note.push(u.tool.clone()) }
                if u.helper { note.push("a helper".into()) }
                if !u.sure { note.push("not certain, so not counted".into()) }
                let known = data::named(&self.names, &u.chat);
                let hidden = u.name == data::HIDDEN || self.names.get(&u.chat).is_some_and(|n| n == data::HIDDEN);
                Who { name: known.or(data::called(&self.names, &u.chat)).unwrap_or(if hidden { data::HIDDEN } else { "A chat with no name" }).into(), how: how[u.how].into(), note: note.join(", ").into(), when: since(u.last, now).into(), chat: if known.is_some() { u.chat.as_str().into() } else { "".into() }, helper: u.helper, sure: u.sure, how_n: u.how as i32 }
            }).collect(), |v| p.set_who(v));
            let most = o.uses.days.iter().map(|d| d.1.iter().sum::<u32>()).max().unwrap_or(0).max(1) as f32;
            use chrono::{Datelike, Local, TimeZone};
            put(p.get_days(), o.uses.days.iter().map(|(t, n)| { let f = |k: usize| n[k] as f32 / most; let day = Local.timestamp_opt(*t, 0).single().map_or(0, |d| d.day()); Day { name: slint::format!("{day}"), a: f(OPENED) + f(RAN), b: f(1), c: f(2), d: f(3), n: n.iter().sum::<u32>() as i32 } }).collect(), |v| p.set_days(v));
            let short_day = |t: i64| Local.timestamp_opt(t, 0).single().map(|dt| dt.format("%-d %b").to_string()).unwrap_or_default();
            let labels: Vec<SharedString> = if o.uses.days.len() >= 14 {
                vec![short_day(o.uses.days[0].0).into(), short_day(o.uses.days[6].0).into(), "Today".into()]
            } else { vec![] };
            put(p.get_day_labels(), labels, |v| p.set_day_labels(v));
            let u = q.used();
            let days_opens: u32 = o.uses.days.iter().map(|d| d.1[OPENED]).sum();
            let days_runs: u32 = o.uses.days.iter().map(|d| d.1[RAN]).sum();
            let is_run = days_runs > days_opens || (days_runs == 0 && days_opens == 0 && u.n[RAN][2] > u.n[OPENED][2]);
            let n14 = if is_run { days_runs } else { days_opens };
            let plus = if d.books.counted && !(is_run && q.least) { "" } else { "+" };
            let (acount, anoun) = if q.private {
                (String::new(), String::new())
            } else if n14 > 0 {
                let noun = if is_run { if n14 == 1 { "confirmed run" } else { "confirmed runs" } } else { if n14 == 1 { "confirmed open" } else { "confirmed opens" } };
                (format!("{}{plus}", number(n14 as i64)), noun.to_string())
            } else if u.meant(2) > 0 && o.uses.days.is_empty() {
                let all_n = if is_run { u.n[RAN][2] } else { u.n[OPENED][2] };
                let noun = if is_run { if all_n == 1 { "confirmed run" } else { "confirmed runs" } } else { if all_n == 1 { "confirmed open" } else { "confirmed opens" } };
                (format!("{}{plus}", number(all_n as i64)), noun.to_string())
            } else {
                (String::new(), String::new())
            };
            p.set_activity_count(acount.into());
            p.set_activity_noun(anoun.into());
            p.set_activity_starts(if !q.private && u.starts[2] > 0 { format!("{}{}", number(u.starts[2] as i64), if d.books.counted { "" } else { "+" }).into() } else { "".into() });
            let alast = if q.private {
                String::new()
            } else if n14 > 0 || u.meant(2) > 0 {
                let t = if is_run { u.last[RAN] } else { u.last[OPENED] };
                let verb = if is_run { "Last run" } else { "Last opened" };
                if t > 0 { format!("{verb} {} at {}.", day(t, now), crate::load::clock(t)) } else { String::new() }
            } else if u.last[LOADED] > 0 {
                format!("Last loaded {} at {}.", day(u.last[LOADED], now), crate::load::clock(u.last[LOADED]))
            } else {
                String::new()
            };
            p.set_activity_last(alast.into());
        }
    }

    /// How a piece is used, in a sentence or three. Only what a record is sure of is counted.
    fn used_line(&self, q: &data::Piece) -> String {
        let (u, d) = (q.used(), &self.desk);
        let from = moment(d.books.from);
        let counted = d.books.counted;
        if q.private { return shelf::used(u, counted) + "." }
        let least = if counted { "" } else { "at least " };
        // A few uses are on record with no date.
        let last = |t: i64| if t > 0 { format!(", last {}", moment(t)) } else { String::new() };
        let mut v = vec![];
        if u.never() && u.unsure > 0 { return "There are possible uses, but none are confirmed.".into() }
        if u.never() && !counted { return "No use is on record. The records miss some, so whether it's used isn't known.".into() }
        if u.n[OPENED][2] > 0 && self.here.page == LIST {
            let chats=if u.n[RAN][2] == 0 { format!(", by {least}{}",many(u.chats[2],"chat","chats")) } else {String::new()};
            let t=u.last[OPENED];
            let at=if t<=0 {String::new()} else {
                let date=day(t,d.now);
                let prefix=if u.n[OPENED][2]>1 {", last opened"} else {","};
                format!("{prefix} {date} at {}",crate::load::clock(t))
            };
            v.push(format!("Opened {least}{}{chats}{at}.",times(u.n[OPENED][2])));
        }
        else if u.n[OPENED][2] > 0 { v.push(format!("Opened {least}{}{} since {from}{}.", times(u.n[OPENED][2]), if u.n[RAN][2] == 0 { format!(" by {least}{}", many(u.chats[2], "chat", "chats")) } else { String::new() }, last(u.last[OPENED]))) }
        else if u.never() && !q.least { v.push(format!("No record of anybody using it since {from}, when the records start.")) }
        else if u.n[RAN][2] == 0 && !q.least && counted { v.push(format!("Never opened since {from}, when the records start.")) }
        if q.least && u.n[RAN][2] == 0 { v.push("How often it's run isn't known: the records miss some runs.".into()) }
        if u.n[RAN][2] > 0 { v.push(format!("Run {}{} since {from}{}.", if q.least { "at least " } else { least }, times(u.n[RAN][2]), last(u.last[RAN]))) }
        if u.n[1][2] > 0 { v.push(format!("It came up in searches {least}{}.", times(u.n[1][2]))) }
        if u.n[2][2] > 0 { v.push(format!("A hook put it in front of a chat {least}{}.", times(u.n[2][2]))) }
        if u.n[LOADED][2] > 0 { v.push(format!("Loaded at the start of {least}{} of {}.", number(u.starts[2] as i64), many(d.books.starts[2], "chat", "chats"))) }
        if u.unsure > 0 { v.push(format!("{} not certain, so not counted.", if u.unsure == 1 { "One more is".into() } else { format!("{} more are", u.unsure) })) }
        v.join(" ")
    }

    fn used(&mut self, p: &Page, mut ids: Vec<u32>) {
        let d = self.desk.clone();
        let (b, h, now) = (&d.books, self.here.clone(), self.desk.now);
        let s = h.span;
        // Out of how many, and how many times today: of what's picked, as the list is.
        // Private entries have aggregate totals only. A missing file with no
        // history cannot be classed as either used or unused.
        let of = ids.len();
        let aside = ids.iter().filter(|i| d.piece(**i).aside).count();
        p.set_usage_scope(slint::format!("{} on shelves · {} set aside · private items excluded", number((of - aside) as i64), number(aside as i64)));
        let opens: u32 = ids.iter().map(|i| d.piece(*i).used().n[OPENED][s]).sum();
        let period = match s { 0 => "today".into(), 1 => "in 7 days".into(), _ if b.from > 0 => format!("since {}", day(b.from, now)), _ => "in all records".into() };
        let last = ids.iter().copied().filter(|i| {
            let q = d.piece(*i);
            !q.private && q.used().n[OPENED][s] > 0 && q.used().last[OPENED] > 0
        }).max_by_key(|i| d.piece(*i).used().last[OPENED]);
        let whole = h.filter.is_none() && self.kind_now() == ALL && h.typed.trim().is_empty();
        p.set_span(s as i32);
        p.set_used_tab(h.used_tab);
        put(p.get_spans(), vec!["Today".into(), "7 days".into(), slint::format!("Since {}", day(b.from, now))], |v| p.set_spans(v));
        p.set_starts_line(if b.helpers { "Put in front of a chat when it starts. Loading isn't reading." } else { "Loaded when a chat starts, which isn't reading. Some helpers aren’t counted yet." }.into());
        let mut starts: Vec<u32> = ids.iter().copied().filter(|i| d.piece(*i).used().starts[s] > 0).collect();
        starts.sort_by_key(|i| { let u = d.piece(*i).used(); (std::cmp::Reverse(u.starts[s]), u.n[OPENED][s], *i) });
        p.set_starts(ModelRc::new(Lines::new(d.clone(), starts.clone(), Rows::Starts(s, b.starts[s]))));
        let only = !ids.is_empty() && ids.iter().all(|i| d.piece(*i).partial);
        // The absence of a record is about the whole history, even when the other lists show today.
        let never: Vec<u32> = ids.iter().copied().filter(|i| no_record(d.piece(*i))).collect();
        let from = if b.from > 0 { format!("since {}", moment(b.from)) } else { "in all records (start unknown)".into() };
        p.set_never_line(slint::format!("{} of {} {from}. Some uses may be missing.", number(never.len() as i64), number(of as i64)));
        p.set_never_none("No matching pieces.".into());
        p.set_never(ModelRc::new(Lines::new(d.clone(), never.clone(), Rows::Never)));
        p.set_lost(list(b.lost[s].iter().filter(|l| !data::unasked(&l.words)).map(|l| Fact { name: l.words.as_str().into(), value: if l.times > 1 { slint::format!("{}, last {}", times(l.times), since(l.last, now)) } else { since(l.last, now).into() } }).collect()));
        let blank = b.lost[s].iter().filter(|l| data::unasked(&l.words)).map(|l| l.times).sum::<u32>();
        p.set_lost_line(slint::format!("{}.{} Click one to look for it now.", many(b.lost[s].iter().map(|l| l.times).sum::<u32>(), "search found nothing", "searches found nothing"), if blank > 0 { format!(" The words of {blank} aren't on record, or haven't been read yet.") } else { String::new() }));

        ids.retain(|i| { let q = d.piece(*i); only || !q.partial && q.used().n.iter().any(|n| n[s] > 0) });
        let used = ids.len();
        p.set_counted(b.counted);
        let sort = if only { 5 } else { h.used_sort };
        let heading = ["Most opened", "Most runs", "Most chats", "Most search results", "Most loads at start", "Last opened or run"]
            .get(sort as usize).copied().unwrap_or("Last opened or run");
        p.set_used_name(slint::format!("{heading} {period}{}", if !b.counted || only { ". + means at least" } else { "" }));
        p.set_used_sort(sort);
        ids.sort_by_key(|i| {
            let u = d.piece(*i).used();
            let main = match sort { 0 => u.n[OPENED][s] as i64, 1 => u.n[RAN][s] as i64, 2 => u.chats[s] as i64, 3 => u.n[1][s] as i64, 4 => u.n[LOADED][s] as i64, _ if u.meant(s) != 0 => u.meant_last(), _ => 0 };
            (std::cmp::Reverse((main, u.meant(s), u.n[1][s])), *i)
        });
        let most = ids.iter().map(|i| d.piece(*i).used().n[OPENED][s]).max().unwrap_or(0);
        p.set_used(ModelRc::new(Lines::new(d.clone(), ids.clone(), Rows::Used(s, most))));
        if let Some(i) = last {
            let q = d.piece(i);
            let by = b.last.as_ref().filter(|(id, _, _)| q.id == *id)
                .and_then(|(_, _, c)| data::named(&self.names, c)).map_or(String::new(), |n| format!(" by {n}"));
            p.set_last_open(d.book(i, s));
            p.set_last_open_by(slint::format!("{}{by}", moment(q.used().last[OPENED])));
        } else {
            p.set_last_open(Default::default());
            p.set_last_open_by("".into());
        }
        let mut f: Vec<(String, String)> = vec![];
        // Yesterday only counts if the records were there for all of it.
        let beside = if s == 0 && whole && b.counted && b.from <= data::midnight(now, 1) { format!("opened today, {} by now yesterday", number(b.yesterday as i64)) } else { format!("opened {period}") };
        let least = if b.counted { "" } else { "at least " };
        f.push((format!("{least}{}", number(opens as i64)), beside));
        if !only { f.push((format!("{least}{} of {}", number(used as i64), number(of as i64)), format!("used {period}"))) }
        f.push((many(b.lost[s].iter().map(|l| l.times).sum::<u32>(), "search", "searches"), format!("found nothing {period}")));
        f.push((moment(b.made), "is when it was counted".into()));
        put(p.get_figures(), f.into_iter().map(|(v, n)| Fact { name: n.into(), value: v.into() }).collect(), |v| p.set_figures(v));
        // Keep an explicit "Who used it" request. Otherwise follow the list that's on screen.
        let wide = self.size.0 > 2144.;
        let linked = h.used_tab == 0 && h.typed.trim().is_empty() && self.at().is_some_and(|i| ids.contains(&i) || never.contains(&i) || starts.contains(&i)) && self.back.last().is_some_and(|prev| prev.picked.is_some() && prev.picked == h.picked && matches!(prev.page, LIST | READ));
        self.ids = match h.used_tab {
            1 if !wide => starts.clone(),
            2 if !wide => Vec::new(),
            3 if !wide => never.clone(),
            _ => ids,
        };
        if !linked && self.at().is_none_or(|i| !self.ids.contains(&i) && !(wide && (starts.contains(&i) || never.contains(&i)))) {
            self.here.picked = self.ids.first().map(|i| d.piece(*i).id)
        }
    }

    fn order(&self, p: &Page) {
        let d = &self.desk;
        let (b, now) = (&d.books, d.now);
        let most = b.steps.iter().map(|s| s.count).max().unwrap_or(0).max(1) as f32;
        put(p.get_stops(), b.steps.iter().map(|s| {
            let say = match s.name.as_str() {
                "written" => "A chat saves a report, a rule, or a note.",
                "scanned" => "A scan of the folders finds what's new or changed.",
                "indexed" => "Its words go into the search index.",
                "found by a search" => "An agent's search brings it up.",
                "opened by a chat" => "A chat opens the file itself.",
                "put into the work" => "A find from it is marked in use, with proof.",
                _ => "",
            };
            let mut name = s.name.clone();
            if let Some(c) = name.get_mut(..1) { c.make_ascii_uppercase() }
            let least = if b.counted || !matches!(s.name.as_str(), "found by a search" | "opened by a chat") { "" } else { "at least " };
            let count = if s.waiting > 0 { format!("{least}{} today, {} waiting", number(s.count), number(s.waiting)) } else { format!("{least}{} today", number(s.count)) };
            Stop { name: name.into(), say: say.into(), count: count.into(), when: if s.ran > 0 { slint::format!("Last {}", since(s.ran, now)) } else { "When it last ran isn't known".into() }, fault: s.fault.as_str().into(), state: if !s.fault.is_empty() { 2 } else if s.waiting > 0 { 1 } else { 0 }, wide: 2. + 12. * (s.count as f32 / most).sqrt() }
        }).collect(), |v| p.set_stops(v));

        let [all, on, private, aside, gone] = b.shelved;
        let new = if b.unread > 0 { format!(" {} new, not read yet.", number(b.unread)) } else { String::new() };
        p.set_shelved(if all == 0 { new.trim().into() } else { slint::format!("Of {}, {} on the shelves. The rest: {} private, {} set aside as old copies, logs, or somebody else's files, and {} gone from the disk.{new}", many(all, "report", "reports"), if on == 1 { "1 is".into() } else { format!("{} are", number(on)) }, number(private), number(aside), number(gone)) });
        put(p.get_homes(), KINDS.iter().enumerate().filter_map(|(k, kind)| {
            let of: Vec<&data::Piece> = b.pieces.iter().filter(|q| q.kind == k).collect();
            if of.is_empty() { return None }
            let n: [u64; WAYS] = std::array::from_fn(|h| of.iter().map(|q| q.used().n[h][2] as u64).sum());
            let all: u64 = n.iter().sum();
            let partial = of.iter().any(|q| q.least);
            let mut parts: Vec<(u64, &str)> = n.into_iter().zip(["a chat opens it", "a search brings it up", "a hook shows it", "loaded when a chat starts", "a chat runs it"]).filter(|x| x.0 > 0).collect();
            parts.sort_by_key(|x| std::cmp::Reverse(x.0));
            let mut way = if all == 0 { "No use on record yet".into() } else { parts.iter().map(|(n, s)| format!("{s} {}%", ((*n as f64 / all as f64) * 100.).round().max(1.))).collect::<Vec<_>>().join(", ") };
            // A share of a count that misses some would be wrong.
            if !b.counted { way = "the records miss some uses, so the shares aren't known".into() }
            else if partial { way = if n[RAN] > 0 { format!("run at least {}. The records miss some runs", times(n[RAN] as u32)) } else { "how often they're run isn't known".into() } }
            if let Some(c) = way.get_mut(..1) { c.make_ascii_uppercase() }
            let t: [u64; WAYS] = std::array::from_fn(|h| of.iter().map(|q| q.used().n[h][0] as u64).sum());
            Some(Home { name: kind.1.into(), count: number(of.len() as i64).into(), place: kept(&of).into(), way: way.into(), today: { let mut v = vec![]; if t[RAN] > 0 { v.push(format!("run {}{}", if partial || !b.counted { "at least " } else { "" }, times(t[RAN] as u32))) } if t[RAN] == 0 || t[0] > 0 { v.push(if t[0] == 0 { if b.counted { "not opened" } else { "not known" }.into() } else { format!("opened {}{}", if b.counted { "" } else { "at least " }, times(t[0] as u32)) }) } if t[1] > 0 { v.push(format!("in searches {}{}", if b.counted { "" } else { "at least " }, times(t[1] as u32))) } let mut s = v.join(", "); if let Some(c) = s.get_mut(..1) { c.make_ascii_uppercase() } s.into() }, on: 0, kind: k as i32 })
        }).collect(), |v| p.set_homes(v));

        // Two different totals: everything the searches gave, and what of it is a piece here.
        let [from, n, gave, ours] = b.looked;
        p.set_trail_head(if n == 0 { "".into() } else { slint::format!("{} since {} gave {}. {} of those {} matched to a piece here. A long answer can be cut short in the records, so some matches are missing.", many(n, "search", "searches"), day(from, now), many(gave, "result", "results"), number(ours), if ours == 1 { "is" } else { "are" }) });
        p.set_trail(list(b.recent.iter().take((((self.size.1 - 62. - 204. - 356. - 134.) / 32.) as usize).max(8)).map(|s| {
            let who = self.names.get(&s.chat).filter(|n| !n.is_empty()).map_or(String::new(), |n| format!(", for {n}"));
            let opened = b.at.get(&s.opened).copied().filter(|_| s.opened != 0);
            let note = if s.opened < 0 { format!("{}{who}", many(s.results, "result", "results")) } else if s.results == 0 { format!("Found nothing{who}") } else { format!("{}{who}. {}", many(s.results, "result", "results"), opened.map_or("No record that one was opened".into(), |i| format!("It opened: {}", d.piece(i).title))) };
            Mark { t: if s.words.is_empty() { "The words aren't on record".into() } else { s.words.as_str().into() }, state: if data::unasked(&s.words) { 2 } else { (s.results == 0) as i32 }, note: note.into(), sub: crate::load::clock(s.at).into(), piece: opened.map_or(-1, |i| i as i32) }
        }).collect()));
    }
}

fn said(ui: &slint::Weak<Main>, hidden: u32, r: Result<String, String>) {
    let _ = ui.upgrade_in_event_loop(move |ui| {
        let Some(l) = library() else { return };
        let mut l = l.borrow_mut();
        if l.hidden != hidden { return }
        l.note = match r { Ok(s) => (s, false), Err(s) => (s, true) };
        l.show();
        ui.window().request_redraw();
    });
}

/// Sets a list only when it differs, so what's on the page isn't made again for nothing.
fn put<T: Clone + PartialEq + 'static>(was: ModelRc<T>, v: Vec<T>, set: impl FnOnce(ModelRc<T>)) {
    use slint::Model;
    if was.row_count() == v.len() && was.iter().zip(&v).all(|(a, b)| a == *b) { return }
    set(list(v))
}

/// The start of it, ending at a word.
fn brief(s: &str, most: usize) -> String {
    let Some((end, _)) = s.char_indices().nth(most) else { return s.into() };
    let s = &s[..end];
    format!("{}…", s[..s.rfind(' ').unwrap_or(end)].trim_end_matches([',', '.', ':', ';']))
}
/// Where it's listed: 0 on the shelves, 1 with the old copies, 2 with the private ones.
/// Only the writer knows when a step ran. A file date or the map's refresh time isn't that.
fn index_line(steps: &[data::Step], now: i64) -> (String, bool) {
    let step = |name: &str| steps.iter().find(|s| s.name == name);
    let indexed = step("indexed");
    // A daily review fault stays on the index step even after a successful scan.
    if let Some(s) = indexed.filter(|_| step("scanned").is_none_or(|scan| scan.fault.is_empty())) {
        if s.fault.starts_with("Daily Library review failed.") { return ("Daily review failed".into(), true) }
        if s.fault == "The daily Library review is overdue." { return ("Daily review overdue".into(), true) }
    }
    let fault = indexed.filter(|s| !s.fault.is_empty())
        .or_else(|| step("scanned").filter(|s| !s.fault.is_empty()));
    let Some(s) = fault.or(indexed) else { return ("Index status and age unknown".into(), true) };
    let (state, warn) = if let Some(f) = fault {
        let why = f.fault.to_lowercase();
        (if why.contains("stuck") || why.contains("stalled") { "stuck".into() } else { "failed".to_owned() }, true)
    } else if s.waiting > 0 { (format!("{} waiting", number(s.waiting)), true) }
    else if s.ran <= 0 || s.ran > now { return ("Index status and age unknown".into(), true) }
    else { ("worked".into(), false) };
    let at = if s.ran <= 0 || s.ran > now { "age unknown".into() }
        else if s.ran >= data::midnight(now, 0) { format!("last run {}", crate::load::clock(s.ran)) }
        else { format!("last run {}", moment(s.ran)) };
    (format!("Index {state}, {at}"), warn)
}

#[test]
fn index_status_comes_only_from_the_scan_and_index_steps() {
    let now = 1_800_000_000;
    let step = |name: &str, ran, waiting, fault: &str| data::Step {
        name: name.into(), ran, waiting, fault: fault.into(), count: 0
    };
    let line = |v: &[data::Step]| index_line(v, now);
    assert_eq!(line(&[step("indexed", now, 0, "Daily Library review failed. No decisions from that run were applied.")]), ("Daily review failed".into(), true));
    assert_eq!(line(&[step("indexed", now, 0, "The daily Library review is overdue.")]), ("Daily review overdue".into(), true));
    assert_eq!(line(&[]), ("Index status and age unknown".into(), true));
    assert!(line(&[step("indexed", now + 1, 0, "")]).0.contains("unknown"));
    assert_eq!(line(&[step("indexed", 0, 2, "")]), ("Index 2 waiting, age unknown".into(), true));
    assert!(line(&[step("indexed", now, 2, "stalled")]).0.starts_with("Index stuck"));
    assert!(!line(&[step("indexed", now - 31 * 86400, 0, "")]).0.contains("working"));
    assert!(line(&[step("indexed", now, 1, "locked")]).0.starts_with("Index failed"));
    assert!(line(&[step("indexed", now, 0, ""), step("scanned", now, 0, "error")]).1);
    assert_eq!(line(&[step("indexed", now, 0, ""), step("written", now, 0, "error")]),
        (format!("Index worked, last run {}", crate::load::clock(now)), false));
}

fn place_of(q: &data::Piece) -> i32 { if q.private { 2 } else { q.aside as i32 } }
/// A possible use still leaves a record. Private and missing pieces aren't candidates.
fn no_record(p: &data::Piece) -> bool {
    !p.private && !p.gone && p.tally.is_none()
}

#[test]
fn partial_history_still_lists_pieces_without_a_record() {
    let mut p = data::Piece { partial: true, least: true, ..Default::default() };
    assert!(no_record(&p));
    p.tally = Some(Box::new(data::Tally { unsure: 1, ..Default::default() }));
    assert!(!no_record(&p));
    p.tally.as_mut().unwrap().n[LOADED][2] = 1;
    p.tally.as_mut().unwrap().unsure = 0;
    assert!(!no_record(&p));
    assert!(!no_record(&data::Piece { private: true, ..Default::default() }));
    assert!(!no_record(&data::Piece { gone: true, ..Default::default() }));
}
fn times(n: u32) -> String { match n { 1 => "once".into(), 2 => "twice".into(), n => format!("{} times", number(n as i64)) } }

fn month_name(m: i32, now: i64) -> String {
    if m == 0 { return "No date".into() }
    let n = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"][(m % 12) as usize];
    if data::month(now) / 12 == m / 12 { n.into() } else { format!("{n} {}", m / 12) }
}

fn when(t: i64) -> String {
    use chrono::{Local, TimeZone};
    Local.timestamp_opt(t, 0).single().filter(|_| t > 0).map_or("Not known".into(), |d| d.format("%-d %b %Y").to_string())
}

/// A path without the part every path here starts with.
fn short(p: &str) -> String {
    let home = std::env::var("USERPROFILE").unwrap_or_default().replace('\\', "/");
    p.strip_prefix(&home).map_or(p, |s| s.trim_start_matches('/')).to_owned()
}

/// Where a kind lives: the folder they share, or how many they're in.
fn kept(of: &[&data::Piece]) -> String {
    let dirs: Vec<Vec<String>> = of.iter().filter(|q| !q.path.is_empty()).map(|q| { let s = short(&q.path); let mut v: Vec<String> = s.split('/').map(str::to_owned).collect(); v.pop(); v }).collect();
    let Some(mut shared) = dirs.first().cloned() else { return "Private".into() };
    for d in &dirs { let n = shared.iter().zip(d).take_while(|(a, b)| a == b).count(); shared.truncate(n) }
    let mut all: Vec<&Vec<String>> = dirs.iter().collect();
    all.sort();
    all.dedup();
    match (shared.is_empty(), all.len()) { (false, 1) => shared.join("/"), (false, n) => format!("{n} folders in {}", shared.join("/")), (true, n) => format!("{n} folders") }
}

/// Words with his marked, for a paragraph that runs over more than one line.
fn marked(s: &str, words: &[String]) -> slint::StyledText {
    let md: String = find::cut(s, words).into_iter().map(|(t, m)| { let t = page::safe(&t); if m { format!("<font color=\"#{:06x}\"><b>{t}</b></font>", crate::look::FG) } else { t } }).collect();
    slint::StyledText::from_markdown(&md).unwrap_or_else(|_| slint::StyledText::from_plain_text(s))
}

#[cfg(test)]
mod hiding;
