//! The map itself, the same off screen and in a window: input comes in through Slint, and the picture is drawn just
//! before Slint draws the window.

use crate::find::Finder;
use crate::gpu::{Gpu, Scene};
use crate::hand::Hand;
use crate::scene::{Card, Look, reach, snapped};
use crate::steer::{Place, ROWS, Steer};
use crate::text::Words;
use crate::thumbs::Thumbs;
use crate::load::Trust;
use crate::open::{self, Act};
use crate::tree::{Kind, Tree};
use std::collections::HashSet;
use crate::{Camera, Main, Point, Rect};
use slint::ComponentHandle;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Detail goes at 25% and comes back at 28% (OpenCove's idea), so it never flickers at one edge.
/// It fades over time, never by zoom, so wherever a zoom stops the card is whole.
struct Fade { goes: f32, back: f32, on: bool, shows: f32 }
impl Fade {
    const fn at(goes: f32, back: f32) -> Fade { Fade { goes, back, on: true, shows: 1. } }
    const ALL: [Fade; 3] = [Fade::at(0.25, 0.28), Fade::at(0.42, 0.45), Fade::at(0.56, 0.6)];
}
const FADE_MS: f64 = 120.;
/// Pictures put on the graphics card in one frame, at most. Six at once made one such frame in three late.
const PUT: usize = 2;
/// Cards' words are measured just before they're first seen, for this long in one frame at most.
const MEASURE: Duration = Duration::from_micros(if cfg!(test) { 200 } else { 1500 });

#[derive(Default, Clone, Copy)]
pub struct Drawn { pub cards: u32, pub boxes: u32, pub curves: u32, pub build_us: f32, pub send_us: f32, pub put: u32, pub zoom: f32, pub slip: f32, pub origin: Point, pub slid: bool }

/// Everything the picture depends on besides its place. The last is counted up when the tree or the light changes.
type Key = (u32, [u32; 3], Option<u32>, u32);
/// How far past the screen a picture is built, in pixels.
const PAST: f32 = 256.;

/// Where he was before names were held back, and the cards then. He's there again when they return, unless he went elsewhere.
/// `out` says he was up close to something that left, so the view went out from it. `way` is that thing and all it's in.
pub(crate) struct Unheld { pub place: Place, pub left: Place, pub pair: Option<u64>, pub overview: bool, pub cards: Vec<(u64, Point)>, pub out: bool, pub way: Vec<u64> }

pub struct App {
    pub light: bool,
    pub tree: Tree,
    pub finder: Finder,
    pub steer: Steer,
    pub hours: crate::depth::Hours,
    cards: Vec<Option<Box<Card>>>,
    /// Cards that still show their old words, until their turn to be measured.
    stale: HashSet<u32>,
    /// Some cards weren't measured in time for the last picture, so there's another to make.
    short: bool,
    words: Words,
    thumbs: Thumbs,
    pub gpu: Gpu,
    pub hand: Hand,
    scene: Scene,
    pub size: (f32, f32),
    pub scale: f32,
    pub now: f64,
    /// Pictures and small names, then file names, then everything on the card.
    fades: [Fade; 3],
    drawn_at: f64,
    pub lit: Option<Vec<bool>>,
    pub picked: Option<u32>,
    pub(crate) unheld: Option<Unheld>,
    /// The key, and never the name, of a picked card that went away while T3's chats couldn't be read or checked.
    pub(crate) lost: Option<u64>,
    frame: u32,
    pub changed: u32,
    /// The picture on the graphics card: what it was made from, where the camera was, in pixels, and on which frame.
    built: Option<(Key, Point, u32, u32)>,
    /// It was made with letters of the wrong size, because the right ones weren't ready.
    makeshift: bool,
    more: bool,
    /// What he folded or opened himself, whatever's usual.
    pub over: Rc<HashMap<u64, bool>>,
    pub trust: Trust,
    /// How old the picture is when it's the saved one, from before the first live read.
    pub saved: Option<i64>,
    /// Latest partial read, to show if the startup wait runs out before another read arrives.
    pub pending_read: Option<(Tree, Finder)>,
    /// Answers from opening things, which happens on a thread of its own.
    said: Arc<Mutex<Vec<Result<String, (String, u64)>>>>,
    wake: Arc<dyn Fn() + Send + Sync>,
    started: Instant,
    /// The point under the mouse when it grabbed or turned the wheel: where on the screen, and what was there.
    pin: Option<(Point, Point)>,
    // The exact card or fold button under the press, before another live update can move it.
    press_target: Option<(u64, bool)>,
    /// When and where the button went down.
    down: Option<(f64, Point)>,
    /// It went down as the second of a double-click that's already sending him somewhere, and hasn't moved since.
    echo: bool,
    /// A grab has just stopped a glide, so nothing should move until the hand does.
    held: Option<Camera>,
    /// Glides stopped by a grab, and frames that still moved after one.
    pub grabs: (u32, u32),
    pub last: Drawn,
    /// Counted up whenever the tree, or what's open in it, changes: the side and the small map are made again only then.
    pub grown: u32,
    /// Chats and helpers at work, and everything that waits on him, longest first. Made again with each newer map.
    pub at_work: Vec<u32>,
    pub waiting: Vec<u32>,
    /// The card under the mouse that opens something, and its top right corner on the screen.
    pub over_card: Option<(u32, Point)>,
    /// What he asked the Library for, from a card.
    pub to_library: Option<crate::library::Ask>,
    /// For the picture of the next opening: no ages, which would be old by then.
    ageless: bool,
}

/// The small map's size, in the window's units.
pub const MINI: (f32, f32) = (228., 144.);
/// The most a card is ever drawn at there. A card alone would fill it, and before the first map comes "This PC" is alone.
const MINI_MOST: f32 = 0.1;

impl App {
    /// How the small map sits on the tree: the scale, and the tree's place at its top left corner.
    pub fn mini(&self) -> (f32, Point) {
        let b = self.tree.bounds;
        let k = ((MINI.0 - 16.) / b.w.max(1.)).min((MINI.1 - 16.) / b.h.max(1.)).min(MINI_MOST);
        (k, Point::new(b.x + b.w / 2. - MINI.0 / 2. / k, b.y + b.h / 2. - MINI.1 / 2. / k))
    }

    /// The whole tree as small blocks, twice the size it's shown at so it's sharp on a dense screen.
    fn mini_picture(&self) -> slint::Image {
        let (k, o) = self.mini();
        let (w, h) = ((MINI.0 * 2.) as i32, (MINI.1 * 2.) as i32);
        let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(w as u32, h as u32);
        let px = buf.make_mut_slice();
        for i in &self.tree.shown {
            let n = &self.tree.nodes[*i as usize];
            let c: u32 = match n.state { crate::tree::State::Waiting => crate::look::WAIT, crate::tree::State::Failed => crate::look::FAIL, crate::tree::State::Working => crate::look::WORK, _ => match n.kind { crate::tree::Kind::Pc => crate::look::FG, crate::tree::Kind::Project => crate::look::SOFT, _ => crate::look::FAINT } };
            let c = if matches!(n.kind, Kind::Project | Kind::Chat | Kind::File | Kind::Mini) {
                let [r,g,b]=crate::look::lch(if self.light {0.54} else {0.74},0.12,n.hue);
                u32::from_be_bytes([0,r,g,b])
            } else {crate::look::colour(self.light, c)};
            let (x, y) = (((n.r.x - o.x) * k * 2.) as i32, ((n.r.y - o.y) * k * 2.) as i32);
            let (x2, y2) = ((x + (n.r.w * k * 2.) as i32).max(x + 2), (y + (n.r.h * k * 2.) as i32).max(y + 2));
            for yy in y.max(0)..y2.min(h) { for xx in x.max(0)..x2.min(w) { px[(yy * w + xx) as usize] = slint::Rgba8Pixel::new((c >> 16) as u8, (c >> 8) as u8, c as u8, 255) } }
        }
        slint::Image::from_rgba8(buf)
    }

    /// Where the window is on the small map: x, y, width, and height, kept inside it.
    pub fn view(&self) -> [f32; 4] {
        let (k, o) = self.mini();
        let (c, z) = (self.hand.cam.origin, self.hand.cam.zoom());
        let f = |v: f32, most: f32| v.clamp(0., most);
        let (x, y) = (f((c.x - o.x) * k, MINI.0 - 4.), f((c.y - o.y) * k, MINI.1 - 4.));
        let (x2, y2) = (f((c.x + self.size.0 / z - o.x) * k, MINI.0), f((c.y + self.size.1 / z - o.y) * k, MINI.1));
        [x, y, (x2 - x).max(4.), (y2 - y).max(4.)]
    }

    /// The way down to the picked card or, up close, to the one nearest the middle. Far out there's none to show.
    fn way(&self) -> Vec<u32> {
        use crate::tree::What;
        let z = self.hand.cam.zoom();
        let near = || {
            // A large screen can fit the whole map above the close-up
            // threshold. Its centre isn't a choice of project or chat.
            if self.steer.all || z < 0.42 { return None }
            let m = self.hand.cam.to_world(self.middle());
            let far = |i: &u32| { let r = &self.tree.nodes[*i as usize].r; (r.x + r.w / 2. - m.x).hypot(r.y + r.h / 2. - m.y) };
            self.tree.shown.iter().copied().min_by(|a, b| far(a).total_cmp(&far(b)))
        };
        let Some(i) = self.picked.or_else(near) else { return vec![] };
        let mut v: Vec<u32> = self.tree.path_up(i).into_iter().filter(|p| *p == i || self.tree.nodes[*p as usize].what != What::List).collect();
        v.reverse();
        v
    }

    pub fn new(gpu: Gpu, tree: Tree, finder: Finder, over: HashMap<u64, bool>, wake: Arc<dyn Fn() + Send + Sync>) -> App {
        let words = Words::new(wake.clone());
        crate::pc::step("letters");
        let size = (gpu.canvas.width() as f32, gpu.canvas.height() as f32);
        let thumbs = Thumbs::new(wake.clone());
        let mut a = App { unheld: None, light: false, ageless: false, to_library: None, finder, steer: Steer::default(), hours: Default::default(), cards: tree.nodes.iter().map(|_| None).collect(), stale: HashSet::new(), short: false, words, thumbs, gpu, hand: Hand::new(Camera::default()), scene: Scene::default(), size, scale: 1., now: 0., fades: Fade::ALL, drawn_at: 0., lit: None, picked: None, lost: None, frame: 0, changed: 0, built: None, makeshift: false, more: false, over: Rc::new(over), trust: Trust::default(), saved: None, pending_read: None, said: Default::default(), wake, started: Instant::now(), pin: None, press_target: None, down: None, echo: false, held: None, grabs: (0, 0), last: Drawn::default(), grown: 1, at_work: vec![], waiting: vec![], over_card: None, tree };
        a.count();
        a.steer.compact = true;
        a.obey();
        a.tree.layout();
        crate::pc::step("laid out");
        let c = a.overview_start();
        a.hand = Hand::new(c);
        a.steer.all = true;
        a
    }

    pub fn theme(&mut self) {
        self.light = !self.light;
        for (card, n) in self.cards.iter_mut().zip(&self.tree.nodes) {
            if let Some(c) = card { c.recolour(n.hue, self.light) }
        }
        self.grown += 1;
        self.changed += 1;
        self.built = None;
    }

    pub fn early(&mut self) { (self.ageless, self.thumbs.off) = (true, true) }

    /// The clock everything that moves goes by.
    pub fn tick(&mut self) { self.now = self.started.elapsed().as_secs_f64() * 1e3 }

    /// A newer map. What he's looking at stays where it is, and so do his folds, his pick, and an open menu's card.
    pub fn arrive(&mut self, tree: Tree, finder: Finder, trust: Trust) {
        self.trust = trust;
        // A partial read at startup must not replace verified chats with an empty list.
        if self.saved.is_some_and(|t| t > 0) && self.trust.keep_saved {
            self.trust.live = false;
            self.pending_read = Some((tree, finder));
            return
        }
        self.pending_read = None;
        self.saved = None;
        self.over_card = None;
        let old = self.held_all();
        // A card can go only because T3's chats couldn't be read, or because a rule changed and they aren't checked against it
        // yet. Then its key is kept until a map with all of them checked says whether it's still there and may be seen.
        let checked = !self.trust.no_records && !self.trust.no_privacy;
        let now = (!checked || self.unheld.is_some()).then(|| self.place());
        let mut unheld = self.unheld.take().filter(|u| now.as_ref().is_some_and(|n| u.still(n)))
            .or_else(|| now.filter(|_| !checked).map(|n| self.unheld_at(n, old.clone())));
        let hold = self.looks_beside();
        let reading = self.depth_target().filter(|_| self.up_close()).map(|i| self.keys_up(i));
        let key = |t: &Tree, i: u32| t.nodes[i as usize].key;
        let visible = |k| tree.find(k).is_some_and(|i| crate::depth::allowed(&tree,i));
        let had = self.picked.map(|i| key(&self.tree, i));
        let picked = had.or(self.lost.filter(|_| checked)).filter(|k| visible(*k));
        let lost = if checked || picked.is_some() { None } else { had.or(self.lost) };
        let menu = self.steer.menu.as_ref().map(|m| key(&self.tree, m.card)).filter(|k| visible(*k));
        self.steer.peek = self.steer.peek.filter(|k| visible(*k));
        use crate::tree::What;
        // Discard a search that would leave a newly private title in the box,
        // even when a different matching row was highlighted.
        if self.steer.hits.get(self.steer.hit).is_some_and(|i| !visible(key(&self.tree, *i)))
            || self.steer.hits.iter().any(|i| {
                let was = &self.tree.nodes[*i as usize];
                match tree.find(was.key) {
                    Some(j) => !crate::depth::allowed(&tree, j),
                    None => self.trust.no_records && matches!(was.what, What::Chat | What::Helper | What::Session | What::Far | What::File | What::Picture),
                }
            }) {
            self.steer.typed.clear();
            self.steer.hits.clear();
            self.steer.hit = 0;
        }
        self.forget_private(&tree, unheld.as_mut());
        let hit = self.steer.hits.get(self.steer.hit).map(|i| key(&self.tree, *i));
        let was = std::mem::replace(&mut self.tree, tree);
        self.finder = finder;
        self.update_hours();
        self.picked = picked.and_then(|k| self.tree.find(k));
        let mut cards: Vec<Option<Box<Card>>> = self.tree.nodes.iter().map(|_| None).collect();
        self.obey();
        self.count();
        self.grown += 1;
        // The same project stays beside the one he's in, as it does when single cards change.
        if was.pair == self.tree.pair { (self.tree.beside, self.tree.hold) = (was.beside, hold) }
        if self.steer.moving { self.tree.layout() } else { self.tree.layout_after(&was) }
        // A card whose words are the same keeps them. One whose words changed shows the old ones until the new ones are
        // measured: an empty box in between was a flash on every update.
        self.stale.clear();
        for (previous, (n, c)) in was.nodes.iter().zip(std::mem::take(&mut self.cards)).enumerate() {
            let (Some(c), Some(i)) = (c, self.tree.find(n.key)) else { continue };
            let m = &self.tree.nodes[i as usize];
            // A one-frame fallback to the old words is unsafe on a privacy change.
            if m.link != n.link || m.hidden != n.hidden || m.hidden && m.name != n.name || !crate::depth::allowed(&self.tree, i) { continue }
            // A parent can keep its own words while a file below it becomes private or changes its name.
            let old = was.summaries.get(previous).and_then(Option::as_deref);
            let new = self.tree.summaries[i as usize].as_deref();
            if old != new || m.state != n.state || m.stopped != n.stopped { continue }
            if new.is_some_and(|s| s.lines().any(|j| {
                let (before,after)=(&was.nodes[j as usize],&self.tree.nodes[j as usize]);
                (before.key,&before.name,before.since,before.time,before.state)!=(after.key,&after.name,after.since,after.time,after.state)
            })) { continue }
            if let Some(j) = new.and_then(|s| s.first()) {
                let (previous, current) = (&was.nodes[j as usize], &self.tree.nodes[j as usize]);
                if previous.key != current.key || previous.name != current.name { continue }
            }
            if (m.kind, &m.name, &m.say, &m.when, m.inside, m.chats, m.kids.len()) == (n.kind, &n.name, &n.say, &n.when, n.inside, n.chats, n.kids.len()) { cards[i as usize] = Some(c) }
            else if m.kind == n.kind { cards[i as usize] = Some(c); self.stale.insert(i); }
        }
        self.cards = cards;
        // A small update can move a card inside its own branch. Following
        // that card would move every stable neighbour across the screen.
        let still = old.iter().filter(|(k, at)| self.tree.find(*k).is_some_and(|i| self.tree.nodes[i as usize].r.origin() == *at)).count();
        let back = unheld.as_ref().filter(|u| checked && !u.out && (u.pair, u.overview) == (self.tree.pair, self.tree.overview));
        if let Some(u) = back { self.hand = Hand::new(u.place.cam); self.settle(u.cards.clone()) }
        else if !self.steer.moving && still > old.len() / 2 { self.changed += 1 } else { self.settle(old) }
        self.follow();
        let borrowed = self.steer.borrowed;
        self.mark_pick(self.picked);
        self.steer.borrowed = borrowed && self.picked.is_some();
        self.lost = lost;
        self.steer.menu = self.steer.menu.take().and_then(|mut m| { m.card = self.tree.find(menu?)?; Some(m) });
        if !self.steer.typed.is_empty() {
            self.steer.hits = self.finder.find(&self.steer.typed);
            self.steer.hit = hit.and_then(|k| { let i = self.tree.find(k)?; self.steer.hits.iter().position(|h| *h == i) }).unwrap_or(0);
        }
        let mut unheld = unheld;
        if checked && let Some(u) = unheld.take_if(|u| u.out) { self.up_close_again(u) }
        else if let Some(way) = reading && self.up_close() && self.depth_target().is_none() {
            self.step_out(&way);
            if let Some(u) = &mut unheld { (u.out, u.way) = (true, way) }
        }
        if !checked { self.unheld = unheld.map(|u| Unheld { left: self.place(), ..u }) }
    }

    /// Some cards say something else, and none came, went, moved, or was hidden: they stay where they are, with new words.
    /// True if any of it can be seen.
    pub fn say(&mut self, cards: impl Iterator<Item = crate::tree::Says>, trust: Trust) -> bool {
        self.trust = trust;
        let (mut seen, mut named, mut activity) = (false, false, false);
        let mut updated = HashSet::new();
        for c in cards {
            let i = c.i as usize;
            // Never on another card, and never a name on one that's hidden, whatever was sent.
            if self.tree.nodes.get(i).is_none_or(|n| n.id != c.words.id || n.hidden && n.name != c.words.name) { continue }
            let (o, had) = (&self.tree.nodes[i], self.cards[i].is_some());
            let look = |n: &crate::tree::Node| (n.state, n.hot, n.gone, n.inside, n.chats, n.logo.clone());
            let (words, was) = (o.words.clone(), look(o));
            let prior = (o.since, o.time, o.stopped);
            c.put(&mut self.tree.nodes[i]);
            let n = &self.tree.nodes[i];
            activity |= was.0 != n.state || was.2 != n.gone;
            let timed=prior!=(n.since,n.time,n.stopped);
            if timed || look(n)!=was || n.name!=words.name || n.path!=words.path {updated.insert(i as u32);}
            let said = (&n.name, &n.say, &n.when) != (&words.name, &words.say, &words.when) || (n.inside, n.chats) != (was.3, was.4);
            named |= n.name != words.name || n.say != words.say;
            // Only a card that was once on the screen has its words measured. Until the new ones are, it shows the old ones.
            seen |= had && (said || timed || look(n) != was);
            if had && (said || timed || look(n) != was) { self.stale.insert(i as u32); }
            self.finder.hear(&self.tree, i as u32);
        }
        self.count();
        self.grown += 1;
        for &i in &updated {
            for owner in self.tree.path_up(i).into_iter().skip(1) {
                if self.cards[owner as usize].is_some() && self.tree.summaries[owner as usize].is_some() {
                    self.stale.insert(owner);
                    seen = true;
                }
            }
        }
        if activity && self.steer.moving && self.reproject() {
            seen = true;
        } else if !updated.is_empty() {
            let next = crate::depth::summaries(&self.tree);
            for (i, (old, new)) in self.tree.summaries.iter().zip(&next).enumerate() {
                if self.cards[i].is_some() && old != new {
                    self.stale.insert(i as u32);
                    seen = true;
                }
            }
            let resized=self.tree.shown.iter().any(|&i| {
                let n=&self.tree.nodes[i as usize];
                if self.tree.overview && n.kind == Kind::Project {
                    let count = |s: &Option<Box<crate::depth::Summary>>| s.as_ref().map_or(0, |s| s.photos.len().min(2));
                    return count(&self.tree.summaries[i as usize]) != count(&next[i as usize])
                }
                n.kind==Kind::Chat && next[i as usize].as_ref().is_some_and(|s| {
                    n.r.h != if self.tree.pair.is_some() {s.card_height(n.r.w)} else {s.height()}
                })
            });
            self.tree.hold = self.looks_beside();
            if resized || self.tree.neighbor_changed() || self.tree.overview && (self.steer.sidebar.active() || activity) {
                let old=self.held(None);
                self.lay();
                self.settle(old);
                self.follow();
                seen=true;
            } else { self.tree.summaries = next; }
        }
        if seen { self.changed += 1 }
        if named && !self.steer.typed.is_empty() {
            let hit = self.steer.hits.get(self.steer.hit).copied();
            self.steer.hits = self.finder.find(&self.steer.typed);
            self.steer.hit = hit.and_then(|i| self.steer.hits.iter().position(|h| *h == i)).unwrap_or(0);
        }
        seen
    }

    /// How wide words are, in ems, in the weight `text::WEIGHTS` numbers.
    pub fn wide(&mut self, s: &str, weight: usize) -> f32 { self.words.line(s, weight).width }

    /// How many frames there have been.
    pub fn frame(&self) -> u32 { self.frame }

    fn held_all(&self) -> Vec<(u64, Point)> { self.held(None) }

    pub fn ask(&mut self, a: Act, i: u32) {
        let n = self.tree.nodes[i as usize].clone();
        let (said, wake) = (self.said.clone(), self.wake.clone());
        std::thread::Builder::new().name("open card".into()).spawn(move || {
            crate::pictures::begin();
            let r = open::act(a, &n).map_err(|e| (e, n.key));
            said.lock().unwrap().push(r);
            wake();
        }).expect("a thread");
    }

    /// What opening said. If it couldn't, the menu offers what still works.
    pub fn hear(&mut self) -> bool {
        let new = std::mem::take(&mut *self.said.lock().unwrap());
        let any = !new.is_empty();
        for r in new {
            match r {
                Ok(s) => self.steer.said = (!s.is_empty()).then_some((s, false)),
                Err((s, k)) => {
                    self.steer.said = Some((s, true));
                    if let Some(i) = self.tree.find(k) {
                        let items: Vec<Act> = self.acts(i).into_iter().filter(|a| matches!(a, Act::CopyLink | Act::CopyPath | Act::Show | Act::CopyResume)).collect();
                        let r = self.tree.nodes[i as usize].r;
                        let at = self.hand.cam.to_screen(Point::new(r.x + r.w, r.y));
                        if !items.is_empty() { self.steer.menu = Some(crate::steer::Menu { card: i, at: Point::new(at.x.clamp(0., self.size.0), at.y.clamp(0., self.size.1)), items, on: 0 }) }
                    }
                }
            }
        }
        any
    }

    pub fn retry(&mut self) {
        collect::check_now();
        self.steer.said = Some(("Reading everything again".into(), false));
    }

    pub fn set_scale(&mut self, scale: f32) {
        if self.scale == scale { return }
        self.scale = scale;
        self.changed += 1;
        if self.steer.all { self.hand = Hand::new(self.overview_start()) }
    }

    /// The window changed size: the top left corner stays where it is.
    pub fn resize(&mut self, w: u32, h: u32) {
        self.over_card = None;
        self.gpu.resize((w, h));
        self.size = (w as f32, h as f32);
        if self.tree.pair.is_some() && self.tree.pair_space != self.size.0 / self.scale {
            self.tree.pair_space=self.size.0/self.scale;
            self.lay();
            self.grown+=1;
            self.hand=Hand::new(self.whole());
        }
        self.built = None;
        self.changed += 1;
        // The whole map fits the new size too, for as long as that's what he's looking at.
        if self.steer.all { let c = self.overview_start(); self.hand = Hand::new(c) }
    }

    /// The card under the mouse that a click on its button opens, and where the button goes: x at its right edge, and y.
    pub fn hover(&mut self, p: Option<Point>) {
        let still = !self.steer.happening && !self.steer.again && !self.hand.moving() && !self.hand.dragging() && self.steer.menu.is_none() && !self.steer.finding && self.steer.peek.is_none();
        let i = p.filter(|_| still).and_then(|p| self.under(p)).filter(|i| self.tree.nodes[*i as usize].r.h * self.hand.cam.zoom() > 12. && self.acts(*i)[0] == Act::Open);
        self.over_card = i.map(|i| {
            let r = self.look(|l| { let (x, w) = l.shape(i); let r = l.tree.nodes[i as usize].r; Rect::new(x, r.y, w, r.h) });
            let at = self.hand.cam.to_screen(Point::new(r.x + r.w, r.y));
            (i, Point::new(at.x.min(self.size.0), at.y.max(0.)))
        });
    }

    /// Measures the words of the cards that are about to be seen. True if some are left for the next frame.
    fn measure(&mut self, all: bool) -> bool {
        let (z, c) = (self.hand.cam.zoom(), self.hand.cam.origin);
        let m = (PAST + 200.) / z;
        let near = Rect::new(c.x - m, c.y - m, self.size.0 / z + 2. * m, self.size.1 / z + 2. * m);
        let (t, mut some) = (Instant::now(), false);
        for i in &self.tree.shown {
            let current = self.cards[*i as usize].as_ref().is_some_and(|c| {
                !matches!(self.tree.nodes[*i as usize].kind, Kind::Pc | Kind::Area)
                    || c.projects == self.tree.project_counts.get(i).copied()
            });
            if current && !self.stale.contains(i) || !reach(&self.tree, *i, z, self.scale).intersects(&near) { continue }
            // One each time at least, or passing over the others could use up the time and leave them for ever.
            if !all && some && t.elapsed() > MEASURE { return true }
            some = true;
            self.cards[*i as usize] = Some(Box::new(Card::new(&self.tree, *i, &mut self.words, self.ageless, self.light)));
            self.stale.remove(i);
        }
        false
    }

    pub fn look_at(&mut self, p: Point, z: f32) {
        self.moved();
        self.still_point();
        let cam = Camera::unsnapped(Point::new(p.x - self.size.0 / 2. / z, p.y - self.size.1 / 2. / z), z);
        self.hand = Hand::new(cam);
        for f in &mut self.fades { f.on = z > f.goes; f.shows = f.on as u32 as f32 }
    }

    /// Still moving, still fading, or something ready that isn't on the card yet.
    pub fn active(&self) -> bool { self.hand.moving() || self.fades.iter().any(|f| f.shows != f.on as u32 as f32) || self.more }

    pub fn update_hours(&mut self) -> bool {
        let next = self.steer.day.as_deref().map(|day| crate::depth::hours(&self.tree, day, crate::load::now())).unwrap_or_default();
        let next_keys: HashSet<u64> = next.iter().filter(|(_, h)| h.iter().any(|&v| v > 0)).map(|(&k, _)| k).collect();
        let shape_changed = next_keys != self.tree.has_hours;
        if next == self.hours && !shape_changed { return false }
        self.hours = next;
        self.tree.has_hours = next_keys;
        if shape_changed && self.tree.overview {
            self.over_card = None;
            let old = self.held(None);
            self.tree.layout();
            if self.steer.all { self.hand = Hand::new(self.overview_start()) } else { self.settle(old) }
            self.grown += 1;
        }
        self.changed += 1;
        true
    }

    fn look<R>(&mut self, f: impl FnOnce(&mut Look) -> R) -> R {
        let picked = self.marked();
        let mut l = Look { hours: &self.hours, light: self.light, tree: &self.tree, cards: &self.cards, words: &mut self.words, thumbs: &mut self.thumbs, scene: &mut self.scene, cam: self.hand.cam, size: self.size, scale: self.scale, still: !self.hand.zooming(), past: if self.hand.zooming() { 0. } else { PAST }, detail: self.fades[0].shows, names: self.fades[1].shows, close: self.fades[2].shows, lit: self.lit.as_deref(), picked, frame: self.frame, drawn: 0, ageless: self.ageless };
        f(&mut l)
    }

    fn marked(&self) -> Option<u32> { self.steer.menu.as_ref().map(|m| m.card).or(self.picked) }

    pub fn draw(&mut self) {
        let t = std::time::Instant::now();
        self.frame += 1;
        self.hand.go(self.now);
        let z = self.hand.cam.zoom();
        let step = ((self.now - self.drawn_at).clamp(0., 50.) / FADE_MS) as f32;
        self.drawn_at = self.now;
        // Names and pictures never go while the whole map just fits, whatever its size: that's where he starts.
        let fits = self.whole().zoom();
        (self.fades[0].goes, self.fades[0].back) = ((fits * 0.8).clamp(0.12, 0.25), (fits * 0.88).clamp(0.13, 0.28));
        for f in &mut self.fades {
            f.on = if f.on { z > f.goes } else { z >= f.back };
            f.shows = (f.shows + if f.on { step } else { -step }).clamp(0., 1.);
            // The first frame has nothing to fade from.
            if self.frame == 1 { f.shows = f.on as u32 as f32 }
        }
        let g = self.gpu.queue.clone();
        let (w, s, l) = (self.words.take(&g, &self.gpu.atlas, 1), self.thumbs.take(&g, &self.gpu.small, &self.gpu.large, self.frame, PUT), self.frame == 1);
        self.more = w == 1 || s == PUT;
        // In a drag or a glide only the place changes, so the last picture slides. It's made again when something else
        // changes, near its edge, and now and then, so the pictures on it still count as seen.
        // In a bounded project view all captions must be present together.
        // A large free-form map still measures offscreen rows in small batches.
        let entering = self.tree.pair.is_some() && self.tree.shown.len() <= 32
            && self.tree.shown.iter().any(|&i| self.cards[i as usize].is_none());
        let short = self.measure(l || entering);
        // Once more when the last of them are done, or what they were stays on the screen.
        if std::mem::replace(&mut self.short, short) || short { self.changed += 1 }
        self.more |= short;
        if std::mem::take(&mut self.words.afresh) { self.changed += 1 }
        let key: Key = (z.to_bits(), std::array::from_fn(|i| self.fades[i].shows.to_bits()), self.marked(), self.changed);
        let at = snapped(self.hand.cam);
        let place = Point::new((at.origin.x * z).round(), (at.origin.y * z).round());
        // New letters matter only if some were missing, and new pictures only where pictures show. Far out, making 10,000
        // cards again for each picture nobody could see was most of the late frames.
        // Logos show further out than that, so a new one has to be drawn, and one whose place went to another picture mustn't slide in with it.
        let over = std::mem::take(&mut self.thumbs.over);
        let news = w > 0 && self.makeshift || s > 0 && self.fades[0].shows > 0. || over;
        // After a short pan a previously refused card can be on screen. Rebuild once where the glide stops.
        let settled = !self.hand.dragging() && !self.hand.moving();
        let slide = self.built.filter(|b| !(settled && self.thumbs.refused && b.1 != place) && b.0 == key && !news && !self.hand.zooming() && self.frame - b.2 < 60)
            .map(|b| (Point::new(b.1.x - place.x, b.1.y - place.y), b.3)).filter(|(d, _)| d.x.abs() <= PAST && d.y.abs() <= PAST);
        let cards = if let Some((_, n)) = slide { (n, at) } else { loop {
            self.words.missing = 0;
            let n = self.look(|l| { l.draw(); (l.drawn, l.cam) });
            if !(l || entering) || self.words.missing == 0 { break n }
            // Only the very first picture waits for its letters.
            while self.words.take(&g, &self.gpu.atlas, 1) == 0 { self.words.wait() }
        } };
        let (cards, cam) = cards;
        if slide.is_none() { self.thumbs.look_ahead(self.frame) }
        self.more |= self.thumbs.soon;
        // A released preview slot needs a fresh pass through the cards, even for the margin.
        if slide.is_none() { self.built = (!self.hand.zooming() && !self.thumbs.soon).then_some((key, place, self.frame, cards)); self.makeshift = self.words.missing > 0 }

        // How far what was under the mouse is from the mouse now, in pixels, as drawn.
        let slip = self.pin.map_or(0., |(at, w)| { let p = cam.to_screen(w); (p.x - at.x).hypot(p.y - at.y) });
        if !self.hand.zooming() && !self.hand.dragging() { self.pin = None }
        if let Some(c) = self.held { if (self.hand.cam.origin.x - c.origin.x).hypot(self.hand.cam.origin.y - c.origin.y) * z > 0.01 || z != c.zoom() { self.grabs.1 += 1 } }
        self.last = Drawn { cards, slip, boxes: self.scene.boxes.len() as u32, curves: self.scene.curves.iter().flatten().map(|c| c.len() as u32).sum(), build_us: t.elapsed().as_secs_f32() * 1e6, send_us: 0., put: (w + s) as u32, zoom: z, origin: cam.origin, slid: slide.is_some() };
        let t = std::time::Instant::now();
        self.gpu.draw(slide.is_none().then_some(&self.scene), slide.map_or(Point::default(), |s| s.0), self.light);
        self.last.send_us = t.elapsed().as_secs_f32() * 1e6;
        if l { self.words.first_drawn() }
    }

    fn press_target(&mut self, p: Point) -> Option<(u64, bool)> {
        let knob = self.knob_at(p);
        let i = knob.or_else(|| self.under(p))?;
        Some((self.tree.nodes[i as usize].key, knob.is_some()))
    }

    pub fn press(&mut self, p: Point) {
        self.down = Some((self.now, p));
        self.echo = self.steer.trip.as_ref().is_some_and(|t| t.repeats(self.now, p));
        // It would stop the glide the first one started.
        if !self.echo { self.grab(p) }
    }

    fn grab(&mut self, p: Point) {
        self.steer.trip = None;
        self.over_card = None;
        self.press_target = self.press_target(p);
        self.pin = Some((p, self.hand.cam.to_world(p)));
        // `cam` is what the last frame drew: any frame after this that differs still moved.
        let drawn = self.hand.cam;
        if self.hand.press(self.now, p) { self.held = Some(drawn); self.grabs.0 += 1 }
    }

    pub fn drag(&mut self, p: Point) {
        // Four pixels is where a click becomes a drag, the same as in `hand`. A drag does catch the glide.
        if let (true, Some((_, from))) = (self.echo, self.down) && (p.x - from.x).hypot(p.y - from.y) >= 4. { self.echo = false; self.grab(from) }
        if !self.hand.dragging() { return }
        self.held = None;
        self.moved();
        self.hand.drag(self.now, p);
        if self.hand.panning() { self.steer.panel = None }
        if let Some(pin) = &mut self.pin { pin.0 = p }
    }

    pub fn release(&mut self, p: Point) {
        let down = self.down.take();
        if std::mem::take(&mut self.echo) { return }
        let view = |a: &App| (a.hand.to, a.tree.overview, a.tree.pair, a.steer.panel);
        let was = view(self);
        self.let_go(p);
        if !self.steer.marked(self.now) && view(self) != was { self.steer.trip = down.map(|(at, p)| crate::steer::Press::new(at, p)) }
    }

    fn dismiss_preview(&mut self, pointer: Option<Point>) {
        if self.steer.panel.take().is_none() { return }
        // Never pair a press on the covered card with the one that closed the preview.
        // Escape and accessibility activation are not pointer gestures.
        self.steer.apart();
        self.steer.trip = pointer.map(|p| crate::steer::Press::new(self.now, p));
    }

    fn let_go(&mut self, p: Point) {
        (self.held, self.pin) = (None, None);
        let pressed = self.press_target.take();
        if self.hand.release(self.now) {
            if self.up_close() && self.depth_target().is_some() {
                self.dismiss_preview(None);
                return
            }
            if self.press_target(p) != pressed { self.steer.apart();return }
            if let Some((key,false))=pressed && self.hand.cam.zoom()>=0.6
                && let Some(i)=self.tree.find(key) && crate::depth::allowed(&self.tree,i) {
                let n=&self.tree.nodes[i as usize];
                let point=self.hand.cam.to_world(p);
                let local=point.y-n.r.y;
                if n.kind==Kind::Chat && let Some(summary)=self.tree.summaries[i as usize].as_deref() {
                    if self.tree.pair.is_some() {
                        let base=n.r.h-12.-summary.lines().count() as f32*27.;
                        let target=summary.lines().nth(((local-base)/27.) as usize);
                        if local>=base && let Some(j)=target {
                            if self.tree.nodes[j as usize].full==Kind::Chat {self.zoom_level(2,Some(j))} else {self.depth_link(j)}
                            return
                        }
                        if let Some(file)=summary.first() {
                            let picture=!summary.photos.is_empty();
                            let label=crate::depth::CHAT_HEAD+if picture {n.r.w*0.61} else {0.};
                            if (label..label+30.).contains(&local) {self.depth_link(file);return}
                            if picture && summary.photos.len()>1 && (label+30. ..label+76.).contains(&local) {
                                let step=crate::depth::thumbnail_width(n.r.w)+5.;
                                let slot=((point.x-n.r.x-11.)/step) as usize;
                                let dx=point.x-n.r.x-11.-slot as f32*step;
                                if dx>=0. && dx<step-5. && let Some(&j)=summary.photos.get(slot) {self.zoom_level(3,Some(j));}
                                return
                            }
                            if (crate::depth::CHAT_HEAD ..base-if summary.helpers>0 {26.} else {0.}).contains(&local) {self.zoom_level(3,Some(file));return}
                        }
                    } else {
                    let row_start=n.r.h-summary.lines().count() as f32*26.;
                    let row = summary.lines().nth(((local-row_start)/26.) as usize);
                    if local>=row_start && let Some(j)=row {
                        if self.tree.nodes[j as usize].full==Kind::Chat { self.zoom_level(2,Some(j)) } else { self.depth_link(j) }
                        return
                    }
                    if let Some(file)=summary.first() {
                        if (96. ..230.).contains(&local) { self.zoom_level(3,Some(file)); return }
                        if (230. ..269.).contains(&local) { self.depth_link(file);return }
                    }
                    }
                }
                let link=match n.kind {
                    Kind::Project=>local<42.,
                    Kind::Chat=>local<38.,
                    Kind::File=>local>=100.,
                    _=>false,
                };
                if link && crate::depth::allowed(&self.tree, i) && crate::library::knows(n).is_some() {self.depth_link(i);return}
            }
            self.click(p)
        }
    }

    pub fn wheel(&mut self, p: Point, notches: f32) {
        if !notches.is_finite() || notches == 0. { return }
        // Decision: manual zoom only changes the camera. The view buttons own
        // the projection and the reading panel, regardless of magnification.
        self.moved();
        self.held = None;
        self.steer.panel = None;
        if self.pin.is_none_or(|(at, _)| at != p) { self.pin = Some((p, self.hand.cam.to_world(p))) }
        // A project's opening view fits its width. Allow the whole height too.
        let b = self.tree.bounds;
        let floor = self.whole().zoom().min(self.size.1 / b.h).min(self.size.0 / b.w) * 0.8;
        self.hand.wheel(self.now, p, notches, floor);
    }

    /// Nothing is held under the mouse while the camera goes somewhere by itself.
    pub fn still_point(&mut self) { (self.pin, self.held, self.steer.panel) = (None, None, None) }

    pub fn under(&mut self, p: Point) -> Option<u32> {
        let w = self.hand.cam.to_world(p);
        // Only cards at that height, since far out a project's box can be wider than its card.
        let near: Vec<(u32, Rect)> = self.tree.shown.iter().rev().map(|i| (*i, self.tree.nodes[*i as usize].r)).filter(|(_, r)| w.y >= r.y && w.y < r.y + r.h).collect();
        self.look(|l| near.into_iter().find(|(i, r)| {
            let (x, wide) = l.shape(*i);
            Rect::new(x, r.y, wide, r.h).contains(w)
        }).map(|n| n.0))
    }

    /// The folded card whose number is here.
    pub fn knob_at(&mut self, p: Point) -> Option<u32> {
        let w = self.hand.cam.to_world(p);
        let near: Vec<u32> = self.tree.shown.iter().rev().copied().filter(|i| { let r = &self.tree.nodes[*i as usize].r; (r.y - 60. ..r.y + r.h + 60.).contains(&w.y) }).collect();
        let found = self.look(|l| near.into_iter().find(|i| l.knob(*i).is_some_and(|k| k.contains(w))));
        found.or_else(|| self.under(p).filter(|i| self.on_mini_knob(*i, p)))
    }

    /// On the number at the right of a small card in a list.
    fn on_mini_knob(&self, i: u32, p: Point) -> bool {
        let n = &self.tree.nodes[i as usize];
        let z = self.hand.cam.zoom();
        let at = self.hand.cam.to_screen(Point::new(n.r.x + n.r.w, n.r.y + n.r.h / 2.));
        n.kind == Kind::Mini && self.tree.children(i).next().is_some() && z >= 0.45 && p.x > at.x - 38. * z && p.x <= at.x && (p.y - at.y).abs() < n.r.h / 2. * z
    }
}

/// Slint's window with the canvas in it, wired to the hand.
pub fn stage(app: App) -> (Main, Rc<RefCell<App>>) {
    let ui = Main::new().unwrap();
    crate::pc::step("screen made");
    crate::folders::bind(&ui);
    crate::look::apply(&ui, app.light);
    ui.set_product_name(crate::NAME.into());
    ui.set_canvas(slint::Image::try_from(app.gpu.canvas.clone()).unwrap());
    let app = Rc::new(RefCell::new(app));
    // Whatever comes in: do it, show what changed around the canvas, and ask for a frame.
    let (a, u) = (app.clone(), ui.as_weak());
    let act = move |f: &dyn Fn(&mut App)| {
        let ui = u.unwrap();
        {
            let mut a = a.borrow_mut();
            a.tick();
            // A plain remark goes with the next thing he does. Something that went wrong stays until he's seen to it.
            if a.steer.said.as_ref().is_some_and(|s| !s.1) { a.steer.said = None }
            f(&mut a)
        }
        show(&ui, &a.borrow());
        // Only now that the map is let go of: the Library looks things up in it.
        let ask = a.borrow_mut().to_library.take();
        if let Some(l) = ask { crate::library::open(Some(l)) }
        ui.window().request_redraw();
    };
    // The mouse comes in the window's units, and the picture is in the screen's own dots.
    let u = ui.as_weak();
    let at = move |x: f32, y: f32| { let s = u.upgrade().map_or(1., |u| u.window().scale_factor()); Point::new(x * s, y * s) };
    let (f, p) = (act.clone(), at.clone()); ui.on_pressed(move |x, y| f(&|a| { a.steer.said = None; a.press(p(x, y)) }));
    let (f, p) = (act.clone(), at.clone()); ui.on_moved(move |x, y| f(&|a| a.drag(p(x, y))));
    let (f, p) = (act.clone(), at.clone()); ui.on_released(move |x, y| f(&|a| a.release(p(x, y))));
    let (f, p) = (act.clone(), at.clone()); ui.on_wheel(move |x, y, d| f(&|a| { a.steer.menu = None; a.wheel(p(x, y), d / 60.) }));
    let (f, p) = (act.clone(), at.clone()); ui.on_secondary(move |x, y| f(&|a| a.open_menu(p(x, y))));
    let (f, p) = (act.clone(), at.clone()); ui.on_hover(move |x, y, on| f(&|a| a.hover(on.then(|| p(x, y)))));
    let f = act.clone(); ui.on_open_it(move || f(&|a| if let Some((i, _)) = a.over_card.take() { a.act(Act::Open, i) }));
    let f = act.clone(); ui.on_back(move || f(&App::go_back));
    let f = act.clone(); ui.on_theme(move || f(&App::theme));
    let f = act.clone(); ui.on_machine(move |l| f(&|a| a.machine(l)));
    let f = act.clone(); ui.on_activity_page(move |open| f(&|a| a.happening(open)));
    let held = Rc::new(std::cell::Cell::new(None));
    let (key, a) = (held.clone(), app.clone());
    ui.on_activity_press(move |i| key.set(a.borrow().tree.nodes.get(i as usize).map(|n| n.key)));
    let f = act.clone(); ui.on_activity_take(move || f(&|a| if let Some(k) = held.take() { a.visit_activity(Some(k)) }));
    let f = act.clone(); ui.on_filter(move |moving| f(&|a| a.filter(moving)));
    let f = act.clone(); ui.on_side_search(move |value| f(&|a| {
        a.steer.sidebar.query = value.to_string();
        a.sidebar_changed();
    }));
    let f = act.clone(); ui.on_fold_side(move |i| f(&|a| {
        let Some(n)=a.tree.nodes.get(i as usize) else {return};
        a.over_card = None;
        let set=&mut a.steer.sidebar.folded;
        if !set.remove(&n.key) {set.insert(n.key);}
        a.grown+=1;
    }));
    let f = act.clone(); ui.on_side_action(move |action| f(&|a| {
        match action {
            0=>{ a.steer.sidebar.query.clear(); a.steer.sidebar.quick=0; a.filter(false); }
            1|2=>a.steer.sidebar.quick^=action as u8,
            3..=6=>a.steer.sidebar.order=(action-3) as u8,
            7=>{
                let keys: Vec<_>=a.side_groups().into_iter().map(|j|a.tree.nodes[j as usize].key).collect();
                let folds=&mut a.steer.sidebar.folded;
                if keys.iter().any(|k|!folds.contains(k)) { folds.extend(keys) }
                else { for key in keys {folds.remove(&key);} }
                a.over_card=None;
                a.grown+=1;
                return
            }
            8=>{ if let Some(row)=a.side().iter().find(|r|!r.area) {a.visit(row.n as u32)} return }
            _=>return
        }
        a.sidebar_changed();
    }));
    let (f, p) = (act.clone(), at.clone());
    ui.on_dismiss_preview(move |x, y| f(&|a| a.dismiss_preview((x >= 0.).then(|| p(x, y)))));
    let f = act.clone(); ui.on_choose_depth(move |level| f(&|a| a.zoom_level(level,None)));
    let f = act.clone(); ui.on_focus_full(move |i| f(&|a| {
        let i = i as u32;
        if crate::depth::allowed(&a.tree,i) && i != crate::tree::NONE { a.act(crate::open::Act::Peek, i); }
    }));
    let f = act.clone(); ui.on_focus_action(move |i,library| f(&|a| {
        let i=i as u32;
        if i==crate::tree::NONE || !crate::depth::allowed(&a.tree,i) {return}
        if library { a.depth_link(i) }
        else { a.zoom_level(if a.tree.nodes[i as usize].full==Kind::Chat {2} else {3},Some(i)) }
    }));
    let f = act.clone(); ui.on_zoom_by(move |closer| f(&|a| a.zoom_by(closer)));
    let f = act.clone(); ui.on_ahead(move || f(&App::go_ahead));
    let f = act.clone(); ui.on_shut(move || f(&|a| { a.steer.menu = None; a.steer.finding = false; a.steer.peek = None }));
    let f = act.clone(); ui.on_look_for(move || f(&|a| a.toolbar(true)));
    let f = act.clone(); ui.on_dismiss_search(move |over| f(&|a| a.dismiss_search(over)));
    let f = act.clone(); ui.on_typed(move |s| f(&|a| a.typed(&s)));
    let f = act.clone(); ui.on_choose(move |i| f(&|a| a.choose(i as usize)));
    // The list can reorder between pointer down and release. Match the row
    // that was pressed even when its index or visible words have changed.
    let held_hit = Rc::new(std::cell::Cell::new(None));
    let (held, a) = (held_hit.clone(), app.clone());
    ui.on_press_hit(move |i| {
        let a = a.borrow();
        held.set(a.steer.hits.get(i as usize).map(|j| a.tree.nodes[*j as usize].key));
    });
    let f = act.clone(); ui.on_take_hit(move || f(&|a| {
        let Some(key) = held_hit.take() else { return };
        let Some(i) = a.steer.hits.iter().position(|j| a.tree.nodes[*j as usize].key == key) else { return };
        a.steer.hit = i;
        a.go_to_hit()
    }));
    let f = act.clone(); ui.on_scroll_hits(move |d| f(&|a| a.step_hit(if d > 0. { -1 } else { 1 })));
    let f = act.clone(); ui.on_next(move || f(&App::next_waiting));
    let f = act.clone(); ui.on_next_working(move || f(&App::next_working));
    let f = act.clone(); ui.on_retry(move || f(&App::retry));
    let f = act.clone(); ui.on_everything(move || f(&|a| a.toolbar(false)));
    let (f, p) = (act.clone(), at.clone()); ui.on_side_press(move |i, x, y| f(&|a| a.side_press(i as u32, p(x, y))));
    let f = act.clone(); ui.on_visit(move |i| f(&|a| a.visit(i as u32)));
    let f = act.clone(); ui.on_mini_at(move |x, y| f(&|a| { let (k, o) = a.mini(); let z = a.hand.cam.zoom(); a.look_at(Point::new(o.x + x / k, o.y + y / k), z) }));
    let f = act.clone(); ui.on_open_peek(move || f(&|a| if let Some(i) = a.steer.peek.and_then(|k| a.tree.find(k)) { let act = a.acts(i)[0]; a.act(act, i) }));
    let u = ui.as_weak();
    ui.on_key(move |k, ctrl, alt, shift| {
        let ui = u.unwrap();
        // Both views use the window's close handler. It needs to borrow the
        // map to save the last view, so do this before dispatching to act.
        if ctrl && k.eq_ignore_ascii_case("q") {
            ui.window().dispatch_event(slint::platform::WindowEvent::CloseRequested);
            return true
        }
        if crate::roadmap::key_down(&ui, &k, ctrl, alt) || crate::library::key_down(&ui, &k, ctrl, alt) { return true }
        if ui.get_library() { return false }
        if ui.get_depth()>=2 && !ui.get_peeking() && k==slint::SharedString::from(slint::platform::Key::Escape) && !ui.get_menu_open() {
            ui.invoke_dismiss_preview(-1., -1.);
            return true
        }
        let used = std::cell::Cell::new(false);
        act(&|a| used.set(a.key(&k, ctrl, alt, shift)));
        used.get()
    });
    crate::library::wire(&ui, &app);
    crate::roadmap::wire(&ui, &app);
    (ui, app)
}

/// The way to what he's looking at. True if it changed.
fn steps(ui: &Main, a: &App) -> bool {
    thread_local! { static WAY: RefCell<(u32, Vec<u32>)> = const { RefCell::new((0, vec![])) } }
    let way = a.way();
    WAY.with_borrow_mut(|w| {
        if w.0 == a.grown && w.1 == way { return false }
        ui.set_steps(slint::ModelRc::new(slint::VecModel::from(way.iter().map(|i| crate::Step { name: if crate::depth::allowed(&a.tree,*i) { a.tree.nodes[*i as usize].title().into() } else { "Private".into() }, n: *i as i32 }).collect::<Vec<_>>())));
        *w = (a.grown, way);
        true
    })
}

/// Where the window is on the small map, and how far in. Set just before each frame. If something new is said, one more
/// frame follows, so it's never left for the next time something moves.
pub fn frame(ui: &Main, a: &App) {
    crate::depth::show(ui,a);
    let z = slint::format!("{:.0}%", a.last.zoom * 100.);
    let mut new = ui.get_zoom() != z;
    if new { ui.set_zoom(z) }
    let [x, y, w, h] = a.view();
    new |= steps(ui, a);
    if new { ui.window().request_redraw() }
    ui.set_view_x(x); ui.set_view_y(y); ui.set_view_w(w); ui.set_view_h(h);
}

fn side_total(count: i32, total: usize) -> slint::SharedString {
    slint::format!("{count} of {}", crate::scene::project_count(total))
}

#[test]
fn project_count_wording() {
    for (total, label, summary) in [
        (0, "0 projects", "0 of 0 projects"),
        (1, "1 project", "1 of 1 project"),
        (2, "2 projects", "2 of 2 projects"),
    ] {
        assert_eq!(crate::scene::project_count(total), label);
        assert_eq!(side_total(total as i32, total).as_str(), summary);
    }
    assert_eq!(side_total(0, 1).as_str(), "0 of 1 project");
    assert_eq!(side_total(1, 2).as_str(), "1 of 2 projects");
}

/// Puts search, the menu, who's waiting, and what was said into Slint. A property that's the same as before costs nothing.
pub fn show(ui: &Main, a: &App) {
    crate::depth::show(ui,a);
    thread_local! { static SHOWN: std::cell::Cell<(u32, Option<u32>)> = const { std::cell::Cell::new((0, None)) } }
    if SHOWN.get() != (a.grown, a.picked) {
        if SHOWN.get().0 != a.grown { ui.set_mini(a.mini_picture()) }
        SHOWN.set((a.grown, a.picked));
        let rows=a.side();
        let count=rows.iter().filter(|l| l.area).map(|l|l.busy).sum::<i32>();
        let total=a.tree.nodes.iter().enumerate().filter(|&(i,n)| n.full==Kind::Project &&
            a.tree.on_laptop(i as u32)==a.steer.laptop && crate::depth::allowed(&a.tree,i as u32)).count();
        ui.set_project_total(total as i32);
        ui.set_groups_closed(a.side_groups().iter().all(|&j|a.steer.sidebar.folded.contains(&a.tree.nodes[j as usize].key)));
        ui.set_side_total(side_total(count, total));
        if ui.get_side_query()!=a.steer.sidebar.query.as_str() {ui.set_side_query(a.steer.sidebar.query.as_str().into())}
        ui.set_side_flags(a.steer.sidebar.quick as i32);
        ui.set_side_sort(a.steer.sidebar.order as i32);
        ui.set_lines(slint::ModelRc::new(slint::VecModel::from(rows)));
    }
    if ui.get_light() != a.light { crate::look::apply(ui, a.light) }
    ui.set_laptop(a.steer.laptop);
    ui.set_copy_age(if a.steer.laptop { crate::laptop::age(&a.tree, crate::load::now()).into() } else { Default::default() });
    ui.set_has_copy(!a.steer.laptop || a.tree.root != 0 && (a.tree.nodes[a.tree.root as usize].time > 0 || !a.tree.nodes[a.tree.root as usize].kids.is_empty()));
    ui.set_moving(a.steer.moving);
    ui.set_no_activity(a.steer.moving && a.tree.shown.len() == 1 && a.picked.is_none());
    ui.set_can_back(a.can_go_back());
    ui.set_can_ahead(a.can_go_ahead());
    steps(ui, a);
    let s = &a.steer;
    let scale = ui.window().scale_factor();
    let (was, now) = (ui.get_finding(), s.finding);
    if ui.get_query() != s.typed.as_str() { ui.set_query(s.typed.as_str().into()) }
    if was != now { ui.set_finding(now); if now { ui.invoke_focus_search() } else { ui.invoke_focus_map() } }
    if now {
        // Nine rows at a time, with the marked one among them, so a list of thousands costs no more than a short one.
        let from = s.hit.saturating_sub(ROWS / 2).min(s.hits.len().saturating_sub(ROWS));
        let rows: Vec<crate::Hit> = s.hits.iter().enumerate().skip(from).take(ROWS).map(|(n, i)| crate::Hit { name: a.tree.nodes[*i as usize].title().into(), home: a.home(*i).into(), what: a.tree.nodes[*i as usize].what.word().into(), when: { let o = &a.tree.nodes[*i as usize]; if o.gone { "Gone" } else { o.when.as_str() }.into() }, gone: a.tree.nodes[*i as usize].gone, on: n == s.hit, n: n as i32 }).collect();
        ui.set_hits(slint::ModelRc::new(slint::VecModel::from(rows)));
        ui.set_found(match (s.typed.trim().is_empty(), s.hits.len()) { (true, _) => "".into(), (_, 0) => "Nothing has that name".into(), (_, n) => slint::format!("{} of {n}", s.hit + 1) });
    }
    let over = a.over_card.filter(|_| !ui.get_library() && !s.happening && !s.finding && s.menu.is_none() && s.peek.is_none());
    ui.set_can_open(over.is_some());
    if let Some((_, p)) = over { ui.set_open_x(p.x / scale); ui.set_open_y(p.y / scale) }
    ui.set_menu_open(s.menu.is_some());
    if let Some(m) = &s.menu {
        ui.set_menu_x(m.at.x / scale);
        ui.set_menu_y(m.at.y / scale);
        ui.set_menu_on(m.on as i32);
        ui.set_menu_items(slint::ModelRc::new(slint::VecModel::from(m.items.iter().map(|i| slint::SharedString::from(i.label(&a.tree.nodes[m.card as usize]))).collect::<Vec<_>>())));
    }
    ui.set_note(s.said.as_ref().map_or("".into(), |n| n.0.as_str().into()));
    ui.set_note_bad(s.said.as_ref().is_some_and(|n| n.1));
    let n = a.waiting.len();
    ui.set_working(a.at_work.len() as i32);
    ui.set_waiting(n as i32);
    ui.set_has_laptop(s.laptop || a.tree.find(crate::tree::key("laptop")).is_some_and(|i| !a.tree.nodes[i as usize].kids.is_empty()));
    ui.set_known(a.saved.is_none() && a.trust.live && crate::window::stale_at().is_none());
    ui.set_waiting_text(match n {
        0 => "Nobody is waiting on you".into(),
        1 => "Someone is waiting".into(),
        _ => slint::format!("{n} waiting on you"),
    });
    let (text, good) = standing(a);
    ui.set_standing(text.into());
    ui.set_standing_good(good);
    a.show_activity(ui);
    ui.set_why(if a.trust.live { "".into() } else { a.trust.why.as_str().into() });
    crate::peek::show(ui, a);
}

/// Whether this is live, and how old it is when it isn't.
fn standing(a: &App) -> (String, bool) {
    let now = crate::load::now();
    let old = |t: i64| match (now - t).max(0) {
        s @ 0..60 => format!("{s} seconds old"),
        s @ 60..3600 => format!("{} min old", s / 60),
        _ => match crate::load::ago(t, now) {
            age if age.ends_with(" h") => format!("from {age} ago"),
            date => format!("from {date}"),
        },
    };
    // Two lines in both, so the opening picture and the map that takes its place give this the same room.
    if a.ageless { return ("Reading again.\nThis is the last map.".into(), false) }
    let held = if a.saved.is_some() { crate::save::names_held() } else { 0 };
    if a.trust.no_privacy || held == 2 { return ("Chats are hidden. Couldn't read the privacy settings.".into(), false) }
    if held == 1 { return ("Chat names hidden while T3 loads.".into(), false) }
    if let Some(t) = a.saved.or_else(crate::window::stale_at) {
        if t == 0 { return ("Reading this PC".into(), false) }
        if a.saved.is_some() && a.trust.keep_saved { return (format!("T3 records unavailable. Saved map is {}. F5 to retry.", old(t)), false) }
        return (format!("Reading again.\nThis is {}.", old(t)), false)
    }
    if a.trust.outside_held { return ("Can't check T3. Other chat names hidden. F5 to retry.".into(), false) }
    if a.trust.local_only {
        if !a.trust.old.is_empty() { return (format!("Couldn't read {}", a.trust.old.join(" or ")), false); }
        return ("On this PC".into(), true);
    }
    if !a.trust.live && a.trust.no_records { return ("T3 chats unavailable. F5 to retry.".into(), false) }
    // Started while T3 was shut: there's no last time it answered, only what it wrote down.
    if !a.trust.live && now - a.trust.heard < 5 { return ("T3 isn't answering. This is from its saved records.".into(), false) }
    if !a.trust.live { return (format!("T3 isn't answering. Chats are {}.", old(a.trust.heard)), false) }
    if !a.trust.old.is_empty() { return (format!("Live, but couldn't read {}", a.trust.old.join(" and ")), false) }
    ("Live".into(), true)
}

#[cfg(test)]
#[path = "steady.rs"]
pub(crate) mod steady;

#[cfg(test)]
mod lost_pick {
    use super::*;
    use crate::window::withhold;
    use collect::{Map, Source, Thing};

    const CHAT: &str = "chat:pc:1";
    const GARDEN: &str = "project:garden";
    /// The map as the reader sends it. Without T3 it has none of T3's projects or chats, and says so.
    fn map(t3: bool, rest: &[&str]) -> Map {
        let source = |status| Source { record: "made up".into(), time: 0, checked: 0, ttl: 30, status, reason: None };
        let row = |id: &str, parent: Option<&str>, kind, state| Thing { id: id.into(), name: format!("Made-up {id}"), parent: parent.map(Into::into), kind, state, proof: "sample", source: "t3".into(), time: 0, facts: vec![] };
        let mut v = vec![row("pc", None, "pc", "snapshot"), row("projects", Some("pc"), "area", "area"), row("root:shed", Some("projects"), "folder", "indexed")];
        if t3 {
            v.push(row(GARDEN, Some("projects"), "project", "unknown"));
            for id in rest { v.push(row(id, Some(GARDEN), "chat", "idle")) }
        }
        Map { version: 2, time: 0, sources: [("shell", "stale"), ("t3", if t3 { "ok" } else { "unknown" })].map(|(k, s)| (k.to_string(), source(s))).into(), things: v.into(), links: Default::default(), counts: Default::default(), homes: Default::default(), paths: Default::default(), privacy_digest: None }
    }
    const ALL: &[&str] = &[CHAT, "chat:pc:2"];
    fn key(id: &str) -> u64 { crate::tree::key(id) }
    fn arrive(a: &mut App, map: &Map, hide: &[&str]) {
        let mut t = crate::load::grow(map, &mut Default::default());
        for id in hide { let i = t.find(key(id)).unwrap(); t.nodes[i as usize].hidden = true }
        let finder = Finder::new(&t);
        a.arrive(t, finder, crate::load::trust(map));
    }
    fn open() -> App {
        let card = crate::gpu::Card::software();
        let t = crate::load::grow(&map(true, ALL), &mut Default::default());
        let finder = Finder::new(&t);
        let mut a = App::new(Gpu::new(&card.device, &card.queue, (1040, 800)), t, finder, Default::default(), Arc::new(|| {}));
        arrive(&mut a, &map(true, ALL), &[]);
        a
    }
    fn picked(a: &App) -> Option<u64> { a.picked.map(|i| a.tree.nodes[i as usize].key) }
    fn choose(a: &mut App, id: &str) { let i = a.tree.find(key(id)).unwrap(); a.pick(Some(i)); assert_eq!(picked(a), Some(key(id))) }

    /// The two ways a picked card goes away without anything having happened to it.
    fn without_t3(a: &mut App) { arrive(a, &map(false, &[]), &[]) }
    fn names_withheld(a: &mut App) { withhold(a, 7) }
    fn settings_unreadable(a: &mut App) { withhold(a, 0) }

    #[test]
    fn moving_cancels_a_replaced_press_and_keeps_the_pick_and_zoom() {
        use crate::tree::{State,Says};
        use crate::hand::Hand;
        let change = |a: &mut App, i: u32, state| {
            let mut n=a.tree.nodes[i as usize].clone(); n.state=state;
            a.say(std::iter::once(Says::of(i,&n)), a.trust.clone());
        };
        let mut a=open();
        a.filter(true); assert_eq!(a.tree.shown,[0]);
        a.look_for();
        assert!(!a.key("M",false,false,true));
        a.typed("M"); assert!(a.steer.moving); assert_eq!(a.steer.typed,"M");
        a.steer.finding=false;
        let one=a.tree.find(key(CHAT)).unwrap();
        change(&mut a,one,State::Working);
        a.go_to(one);
        a.steer.peek=Some(key(CHAT));
        let query=a.tree.nodes[one as usize].name.to_string(); a.typed(&query); assert!(a.steer.hits.contains(&one)); names_withheld(&mut a);
        assert!(a.picked.is_none() && a.steer.peek.is_none() && a.steer.typed.is_empty());
        assert!(a.tree.nodes[one as usize].hidden && !a.tree.shown.contains(&one));
        let ids:Vec<_>=(1..=300).map(|i|format!("chat:pc:{i}")).collect();
        let records=map(true,&ids.iter().map(String::as_str).collect::<Vec<_>>());
        let mut t=crate::load::grow(&records,&mut Default::default());
        let all:Vec<_>=ids.iter().map(|k|t.find(key(k)).unwrap()).collect();
        for &i in &all { t.nodes[i as usize].state=State::Working }
        t.heat(); let f=Finder::new(&t); a.arrive(t,f,crate::load::trust(&records));
        assert!(all.iter().all(|i|a.tree.shown.contains(i)));
        let mut swapped=None;
        for &i in &all {
            let r=a.tree.nodes[i as usize].r;
            a.hand=Hand::new(Camera::unsnapped(Point::new(r.x+r.w/2.-520.,r.y+r.h/2.-400.),1.));
            a.steer.all=false;
            let p=Point::new(520.,400.);
            if a.under(p)!=Some(i) || a.knob_at(p).is_some() { continue }
            a.steer.apart(); a.press(p); change(&mut a,i,State::Quiet);
            a.release(p);
            if let Some(other)=a.picked.filter(|k|*k!=i) { swapped=Some((i,other));break }
            a.pick(None); change(&mut a,i,State::Working);
        }
        let mut a=open();
        let i=a.tree.find(key(CHAT)).unwrap();
        let par=a.tree.nodes[i as usize].par;
        if a.tree.nodes[par as usize].open {a.toggle(par)}
        a.filter(true);a.go_to(i); a.zoom_by(true);
        let before=a.place();
        let mut b=open();b.restore(before.clone(),false);
        assert!(b.steer.moving && b.tree.shown.contains(&i) && b.picked==Some(i));
        assert_eq!(b.place().over,before.over);assert_eq!(b.place().cam.zoom(),before.cam.zoom());
        b.filter(false);
        let off=b.place();

        let mut c=open();c.restore(off.clone(),false);
        assert!(!c.steer.moving && c.place().picked==off.picked && c.place().over==off.over);
        assert_eq!(c.place().cam.zoom(),off.cam.zoom());
        assert!(swapped.is_none() && before.picked==off.picked && before.cam.zoom()==off.cam.zoom());
    }

    #[test]
    fn manual_zoom_keeps_the_view_selection_and_folds_at_every_scale() {
        let mut a = open();
        let project = a.tree.find(key(GARDEN)).unwrap();
        for inside in [false, true] {
            if inside { a.visit(project) } else { a.pick(Some(project)) }
            a.now += 500.; a.hand.go(a.now);
            let r = a.tree.nodes[project as usize].r;
            let p = a.hand.cam.to_screen(Point::new(r.x + r.w / 2., r.y + r.h / 2.));
            let view = |a: &App| (a.tree.overview, a.tree.pair, a.steer.compact, a.picked, a.grown, a.over.clone(), a.steer.back.len());
            let before = view(&a);
            assert_eq!(a.picked, Some(project));
            for by in [1., 1., 1., 8., -8., -8., 1.] {
                a.wheel(p, by);
                a.now += 500.; a.hand.go(a.now);
                assert_eq!(view(&a), before);
                assert!(!a.up_close());
            }
            for key in ["+", "=", "-"] {
                assert!(a.key(key, false, false, false));
                a.now += 500.; a.hand.go(a.now);
                assert_eq!(view(&a), before);
                assert!(!a.up_close());
            }
        }
    }

    /// A high zoom with a selection is still the map. Even losing that
    /// selection on a privacy refresh mustn't send it to another view.
    #[test]
    fn manual_zoom_isnt_a_read_when_a_pick_turns_private() {
        let mut a = open();
        let chat = a.tree.find(key(CHAT)).unwrap();
        a.go_to(chat);
        a.now += 500.; a.hand.go(a.now);
        a.wheel(a.middle(), 20.);
        a.now += 500.; a.hand.go(a.now);
        assert_eq!(a.hand.cam.zoom(), 3.);
        let here = a.place();
        assert_eq!(here.panel, None);
        a.everything();
        a.go_back();
        a.now += 500.; a.hand.go(a.now);
        assert_eq!((a.steer.panel, a.picked), (None, Some(chat)));
        arrive(&mut a, &map(true, ALL), &[CHAT]);
        assert_eq!((a.steer.panel, a.picked, a.tree.pair, a.hand.to.zoom()), (None, None, None, 3.));
    }

    /// Back and Forward restore exactly what was open, even at the same zoom.
    #[test]
    fn opening_previews_never_moves_or_rebuilds_the_map() {
        let mut a = open();
        let one = a.tree.find(key(CHAT)).unwrap();
        for z in [0.55, 1.42, 2.8] {
            let here = Camera::unsnapped(Point::new(23., -89.), z);
            a.hand = Hand::new(here);
            let layout = (a.tree.pair, a.steer.compact, a.grown);
            for level in [2, 3, 2] {
                a.zoom_level(level, Some(one));
                a.now += 500.;
                a.hand.go(a.now);
                assert_eq!(a.steer.panel, Some(level));
                assert_eq!((a.hand.cam, a.hand.to), (here, here));
                assert_eq!((a.tree.pair, a.steer.compact, a.grown), layout);
            }
        }
    }

    #[test]
    fn back_and_forward_bring_the_panel_after_a_drag() {
        let mut a = open();
        let [one, two] = [ALL[0], ALL[1]].map(|id| a.tree.find(key(id)).unwrap());
        let settle = |a: &mut App| { a.now += 500.; a.hand.go(a.now) };
        for level in [2, 3] {
            a.zoom_level(level, Some(one)); settle(&mut a);
            a.zoom_level(level, Some(two)); settle(&mut a);
            a.go_back(); settle(&mut a);
            assert_eq!((a.steer.panel, a.picked), (Some(level), Some(one)));
            a.press(Point::new(500., 400.));
            a.drag(Point::new(540., 400.));
            a.release(Point::new(540., 400.));
            assert_eq!((a.steer.panel, a.picked), (None, Some(one)));
            let panned = a.hand.cam;
            a.go_ahead(); settle(&mut a);
            assert_eq!((a.steer.panel, a.picked), (Some(level), Some(two)));
            a.go_back(); settle(&mut a);
            assert_eq!((a.steer.panel, a.picked), (None, Some(one)));
            assert!((a.hand.cam.origin.x - panned.origin.x).abs() < 0.01);
            a.zoom_by(true); settle(&mut a);
            assert!(!a.up_close());
        }
    }

    /// From one project's chats to a card in another project, every way there is. The card is laid out, and it's on the screen.
    /// Inside a project its quiet chats are folded away, so there it's the project's own card.
    #[test]
    fn every_way_out_of_a_project_lands_on_the_card() {
        use crate::tree::State;
        const POND: &str = "project:pond";
        const FAR: &str = "chat:pc:3";
        let mut m = map(true, ALL);
        let mut v = m.things.iter().cloned().collect::<Vec<_>>();
        let of = |id: &str| v.iter().find(|t| t.id == id).unwrap().clone();
        let (pond, far) = (Thing { id: POND.into(), name: "Made-up pond".into(), ..of(GARDEN) }, Thing { id: FAR.into(), name: "Made-up heron".into(), parent: Some(POND.into()), ..of(CHAT) });
        v.extend([pond, far]);
        m.things = v.into();
        let tree = |state| { let mut t = crate::load::grow(&m, &mut Default::default()); let i = t.find(key(FAR)).unwrap(); t.nodes[i as usize].state = state; t.heat(); t };
        let bad = std::cell::RefCell::new(vec![]);
        let seen = |a: &mut App, id: &str, how: &str| {
            a.now += 5000.; a.hand.go(a.now);
            let i = a.tree.find(key(id)).unwrap();
            if !a.tree.shown.contains(&i) { bad.borrow_mut().push(format!("{how}: the map has no card for {id}")); return }
            let (r, z) = (a.tree.nodes[i as usize].r, a.hand.cam.zoom());
            let p = a.hand.cam.to_screen(Point::new(r.x + r.w / 2., r.y + r.h / 2.));
            if !(p.x > 0. && p.y > 0. && p.x < a.size.0 && p.y < a.size.1) { bad.borrow_mut().push(format!("{how}: {id} is at {p:?}, zoom {z}")) }
        };
        let ways: &[(&str, State, &str, fn(&mut App, u32, u32))] = &[
            ("Enter in Find", State::Quiet, FAR, |a, _, _| { a.look_for(); a.typed("heron"); a.go_to_hit() }),
            ("the next hit", State::Quiet, FAR, |a, _, _| { a.typed("heron"); a.next_hit(1) }),
            ("the next one waiting", State::Waiting, FAR, |a, _, _| a.next_waiting()),
            ("the next one working", State::Working, FAR, |a, _, _| a.next_working()),
            ("a line in What's happening", State::Working, FAR, |a, i, _| { a.happening(true); let k = a.tree.nodes[i as usize].key; a.visit_activity(Some(k)) }),
            ("Show on map from the Library", State::Quiet, FAR, |a, i, _| a.go_to_library_source(i)),
            ("the list at the side", State::Quiet, POND, |a, _, p| a.side_press(p, Point::new(20., 300.))),
            ("a project in Find", State::Quiet, POND, |a, _, _| { a.look_for(); a.typed("pond"); a.go_to_hit() }),
        ];
        // From the overview of projects, and from a map with every project folded, or not.
        for compact in [true, false] {
            for (how, state, id, go) in ways {
                let how = &format!("{how}, compact {compact}");
                let mut a = open();
                let t = tree(*state);
                let finder = Finder::new(&t);
                a.arrive(t, finder, Trust { live: true, ..crate::load::trust(&m) });
                a.steer.compact = compact;
                let [garden, pond, far] = [GARDEN, POND, FAR].map(|k| a.tree.find(key(k)).unwrap());
                a.visit(garden);
                assert_eq!(a.tree.pair, Some(key(GARDEN)), "{how}: he isn't in a project, so this shows nothing");
                seen(&mut a, GARDEN, how);
                assert!(!a.tree.shown.contains(&far), "{how}: it's there already, so this shows nothing");
                go(&mut a, far, pond);
                seen(&mut a, id, how);
                assert!(a.tree.pair != Some(key(GARDEN)), "{how}: still in the first project");
                // And back in the first project, and forward again.
                a.go_back();
                seen(&mut a, GARDEN, &format!("Back after {how}"));
                assert_eq!(a.tree.pair, Some(key(GARDEN)), "Back after {how}");
                a.go_ahead();
                seen(&mut a, id, &format!("Forward after {how}"));
            }
        }
        assert!(bad.borrow().is_empty(), "{}", bad.borrow().join("\n"));
    }

    /// When only one card changes, that card's words are measured again, whichever card it is and whatever changed: on the whole
    /// map, and inside a project.
    #[test]
    fn a_card_that_says_something_else_is_measured_again() {
        use crate::tree::{Says, State, What};
        let mut a = open();
        // Wide enough for the project beside it as well.
        a.size.0 = 2226.;
        for inside in [false, true] {
            let t = steady::made_up(1);
            let finder = Finder::new(&t);
            a.arrive(t.clone(), finder, Trust { live: true, ..Trust::default() });
            a.steer.compact = false;
            a.steer.pair = inside.then(|| key("a0p0"));
            a.fold(|_| {}, None);
            a.hand = crate::hand::Hand::new(a.whole());
            a.measure(true);
            let chats: Vec<u32> = a.tree.shown.iter().copied().filter(|i| a.tree.nodes[*i as usize].what == What::Chat && a.cards[*i as usize].is_some()).collect();
            assert!(chats.len() >= 6 && chats.iter().any(|i| i % 3 == 0), "{} chats", chats.len());
            for &i in &chats {
                for what in ["name", "line", "time", "state"] {
                    let mut n = t.nodes[i as usize].clone();
                    match what { "name" => n.name = "Named again".into(), "line" => n.say = "Something new".into(), "time" => n.when = "9 h".into(), _ => n.state = if n.state == State::Failed { State::Quiet } else { State::Failed } }
                    assert!(a.stale.is_empty());
                    let seen = a.say(std::iter::once(Says::of(i, &n)), Trust { live: true, ..Trust::default() });
                    assert!(seen && a.stale.contains(&i), "inside {inside}: card {i} keeps its old {what}");
                    a.measure(true);
                    a.say(std::iter::once(Says::of(i, &t.nodes[i as usize])), Trust { live: true, ..Trust::default() });
                    a.measure(true);
                    a.stale.clear();
                }
            }
            println!("inside {inside}: {} chats, four changes each", chats.len());
        }
    }


    /// In the Overview, and among one project's chats: a click that sends him somewhere, and a second one before the time for a
    /// double-click is up. The second changes nothing, whatever slid under the pointer: not the way there, and not the end.
    #[test]
    fn a_quick_second_press_is_part_of_the_first() {
        use crate::tree::What;
        // SAFETY: reads a setting.
        let soon = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() } as f64;
        let mut m = map(true, ALL);
        let mut v = m.things.iter().cloned().collect::<Vec<_>>();
        let of = |id: &str| v.iter().find(|t| t.id == id).unwrap().clone();
        let more = ["project:pond", "project:shed", "project:wall"].map(|id| Thing { id: id.into(), name: format!("Made-up {id}"), ..of(GARDEN) });
        let chats = (3..9).map(|n| Thing { id: format!("chat:pc:{n}"), name: format!("Made-up chat {n}"), parent: Some(more[n % 3].id.clone()), ..of(CHAT) }).collect::<Vec<_>>();
        v.extend(more);
        v.extend(chats);
        m.things = v.into();
        let ready = |id: &str| {
            let mut a = open();
            arrive(&mut a, &m, &[]);
            a.now = 1000.;
            a.steer.compact = true;
            a.fold(|_| {}, None);
            a.hand = crate::hand::Hand::new(a.whole());
            assert!(a.tree.overview, "this isn't the Overview, so it shows nothing");
            let i = a.tree.find(key(id)).unwrap();
            let r = a.tree.nodes[i as usize].r;
            let p = a.hand.cam.to_screen(Point::new(r.x + r.w / 2., r.y + r.h / 2.));
            assert_eq!(a.under(p), Some(i), "{id} isn't there to press");
            (a, p)
        };
        let on = |a: &mut App, by: f64| { let end = a.now + by; while a.now < end { a.now = (a.now + 8.).min(end); a.hand.go(a.now) } };
        let click = |a: &mut App, p: Point| { a.press(p); on(a, 24.); a.release(p) };
        let sees = |a: &App| (a.hand.cam, a.tree.pair, a.tree.overview, picked(a), a.steer.back.len());
        // One press on one map, and a second soon after on the other. The second one, down and up, and every step after it.
        let same = |one: &mut App, two: &mut App, p: Point, gap: f64| -> Option<String> {
            click(one, p);
            click(two, p);
            on(one, gap - 24.);
            on(two, gap - 24.);
            two.press(p);
            for step in 0..200 {
                if step == 5 { two.release(p) }
                if sees(one) != sees(two) || one.place() != two.place() { return Some(format!("{gap} ms apart, {} ms later: {:?} instead of {:?}", step * 8, sees(two), sees(one))) }
                on(one, 8.);
                on(two, 8.);
            }
            assert!(!one.hand.moving(), "it never got there");
            None
        };
        let mut bad = vec![];
        for id in [GARDEN, "project:pond", "projects"] {
            for gap in [60., 120., 250., 400., soon - 40.] {
                let (mut one, p) = ready(id);
                let (mut two, _) = ready(id);
                bad.extend(same(&mut one, &mut two, p, gap).map(|b| format!("{id}, {b}")));
                assert!(!one.tree.overview, "{id}: one press goes nowhere, so this shows nothing");
            }
            // A drag catches the glide, from the same spot and from another one, and the map stays under the pointer.
            for off in [0., 90.] {
                let (mut a, p) = ready(id);
                click(&mut a, p);
                on(&mut a, 56.);
                let from = Point::new(p.x + off, p.y);
                a.press(from);
                on(&mut a, 8.);
                a.drag(Point::new(from.x + 6., from.y));
                let held = a.hand.cam.to_world(Point::new(from.x + 6., from.y));
                for n in 1..20 { on(&mut a, 8.); a.drag(Point::new(from.x + 6. + n as f32 * 5., from.y + n as f32 * 3.)) }
                let now = a.hand.cam.to_world(Point::new(from.x + 101., from.y + 57.));
                if a.hand.moving() || (now.x - held.x).hypot(now.y - held.y) > 0.5 { bad.push(format!("{id}: a drag {off} from the press didn't catch the map, {held:?} then {now:?}")) }
                on(&mut a, 200.);
                a.release(Point::new(from.x + 101., from.y + 57.));
                if a.hand.moving() { bad.push(format!("{id}: it went on after the drag")) }
            }
            // One that's too late, or somewhere else, is a click of its own, the same as if there'd been none before it.
            for (gap, off) in [(soon + 100., 0.), (900., 0.), (250., 60.)] {
                let (mut a, p) = ready(id);
                let (mut b, _) = ready(id);
                click(&mut a, p);
                click(&mut b, p);
                on(&mut a, gap - 24.);
                on(&mut b, gap - 24.);
                b.steer.apart();
                let q = Point::new(p.x + off, p.y);
                click(&mut a, q);
                click(&mut b, q);
                on(&mut a, 1600.);
                on(&mut b, 1600.);
                if sees(&a) != sees(&b) || a.place() != b.place() { bad.push(format!("{id}: a press {gap} ms later, {off} away, isn't one of its own")) }
            }
        }
        // A picked chat still opens with the second press.
        let inside = || {
            let (mut a, _) = ready(GARDEN);
            let i = a.tree.find(key(GARDEN)).unwrap();
            a.visit(i);
            on(&mut a, 2000.);
            let older = a.tree.shown.iter().copied().find(|&i| a.tree.nodes[i as usize].what == What::List).expect("the older chats");
            a.toggle(older);
            on(&mut a, 2000.);
            a
        };
        let mut a = inside();
        let chat = a.tree.shown.iter().copied().find(|&i| a.tree.nodes[i as usize].what == What::Chat).expect("a chat to press");
        let r = a.tree.nodes[chat as usize].r;
        let z = a.hand.cam.zoom().min(0.5);
        a.hand = crate::hand::Hand::new(Camera::unsnapped(Point::new(r.x + r.w / 2. - 500. / z, r.y + r.h / 2. - 400. / z), z));
        let q = Point::new(500., 400.);
        assert_eq!(a.under(q), Some(chat));
        a.steer.opened.clear();
        click(&mut a, q);
        on(&mut a, 120.);
        click(&mut a, q);
        let k = a.tree.nodes[chat as usize].key;
        assert_eq!(a.steer.opened, [k], "what a double-click on a chat opened");
        // A press outside the preview closes it without moving the map. Its echo must not touch the chat underneath.
        let close = || {
            let mut a = inside();
            a.hand = crate::hand::Hand::new(Camera::unsnapped(Point::new(r.x + r.w / 2. - 500. / z, r.y + r.h / 2. - 400. / z), z));
            click(&mut a, q);
            assert_eq!(a.picked, Some(chat));
            on(&mut a, 2000.);
            a.zoom_level(3, Some(chat));
            on(&mut a, 2000.);
            a
        };
        let (mut one, mut two) = (close(), close());
        let was = one.hand.cam;
        bad.extend(same(&mut one, &mut two, q, 120.).map(|b| format!("from close up, {b}")));
        for a in [&mut one, &mut two] {
            assert_eq!((a.hand.cam, a.hand.to, a.steer.panel), (was, was, None));
            assert_eq!(a.under(q), Some(chat));
            assert!(a.steer.opened.is_empty());
            // The second press did not grab or mark the exposed card.
            assert!(a.steer.trip.is_some());
        }
        // The X also shields that position. Escape leaves the next click alone.
        for pointer in [Some(q), None] {
            let mut a = close();
            a.dismiss_preview(pointer);
            on(&mut a, 60.);
            a.press(q);
            assert_eq!(a.echo, pointer.is_some());
            a.release(q);
            assert_eq!((a.hand.cam, a.hand.to, a.steer.panel), (was, was, None));
            assert!(a.steer.opened.is_empty());
            assert_eq!(a.steer.marked(a.now), pointer.is_none());
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// What he's reading up close isn't his to see any more, or he goes Back to it. He's never left at nothing: he's at its
    /// project, or at the Overview if that went too. If its name is only held back for a moment, he stays there.
    #[test]
    fn he_is_never_left_up_close_at_nothing() {
        let settle = |a: &mut App| { a.now += 5000.; a.hand.go(a.now) };
        let sees = |a: &App| {
            let (at, z) = (a.hand.cam.origin, a.hand.cam.zoom());
            let screen = Rect::new(at.x, at.y, a.size.0 / z, a.size.1 / z);
            (a.up_close(), a.depth_target().is_some(), a.tree.shown.iter().any(|&i| a.tree.nodes[i as usize].r.intersects(&screen)))
        };
        let out = |a: &App| { let (close, _, any) = sees(a); (close, any) };
        for level in [2, 3] {
            let close = || {
                let mut a = open();
                let i = a.tree.find(key(CHAT)).unwrap();
                a.zoom_level(level, Some(i));
                settle(&mut a);
                assert_eq!(sees(&a), (true, true, true), "he isn't reading, so this shows nothing");
                a
            };
            for (gone, pair, overview) in [(CHAT, Some(key(GARDEN)), false), (GARDEN, None, true)] {
                let said = format!("level {level}, {gone} turned private");
                let mut a = close();
                let past = a.steer.back.len();
                arrive(&mut a, &map(true, ALL), &[gone]);
                settle(&mut a);
                assert_eq!((out(&a), a.tree.pair, a.tree.overview), ((false, true), pair, overview), "{said}");
                assert_eq!((a.steer.back.len(), a.steer.before.is_some()), (past, false), "{said}: a step he didn't take");
                // Back to it, from the Overview.
                let mut a = close();
                a.everything();
                settle(&mut a);
                arrive(&mut a, &map(true, ALL), &[gone]);
                a.go_back();
                settle(&mut a);
                assert_eq!((out(&a), a.tree.pair, a.tree.overview), ((false, true), pair, overview), "{said}, and then Back");
            }
            // Held back for a moment: he sees something meanwhile, and then he's exactly where he was. Or it turns out to be private.
            type Held = fn(&mut App);
            for (n, held) in [without_t3 as Held, names_withheld, settings_unreadable].into_iter().enumerate() {
                let said = format!("level {level}, held back in way {n}");
                let place = |a: &App| ((a.hand.to.origin.x * 100.).round(), (a.hand.to.origin.y * 100.).round(), a.hand.to.zoom(), a.tree.pair, picked(a), a.steer.back.len());
                let mut a = close();
                let was = place(&a);
                for _ in 0..2 {
                    held(&mut a);
                    settle(&mut a);
                    assert_eq!(out(&a), (false, true), "{said}");
                }
                arrive(&mut a, &map(true, ALL), &[]);
                settle(&mut a);
                assert_eq!((sees(&a), place(&a)), ((true, true, true), was), "{said}: it came back");
                held(&mut a);
                arrive(&mut a, &map(true, ALL), &[CHAT]);
                settle(&mut a);
                assert_eq!((out(&a), a.tree.pair), ((false, true), Some(key(GARDEN))), "{said}, and then private");
                // The reader can leave a private chat out of the map altogether. The project it was in is still there.
                let mut a = close();
                held(&mut a);
                settle(&mut a);
                arrive(&mut a, &map(true, &[ALL[1]]), &[]);
                settle(&mut a);
                assert_eq!((out(&a), a.tree.pair), ((false, true), Some(key(GARDEN))), "{said}, and then left out of the map");
                // The same, going Back to it.
                let mut a = close();
                a.everything();
                settle(&mut a);
                held(&mut a);
                a.go_back();
                settle(&mut a);
                arrive(&mut a, &map(true, &[ALL[1]]), &[]);
                settle(&mut a);
                assert_eq!((out(&a), a.tree.pair), ((false, true), Some(key(GARDEN))), "{said}, Back, and then left out of the map");
                // He went elsewhere meanwhile, so that's where he stays.
                let mut a = close();
                held(&mut a);
                settle(&mut a);
                a.zoom_by(false);
                settle(&mut a);
                let moved = a.hand.to.zoom();
                arrive(&mut a, &map(true, ALL), &[]);
                settle(&mut a);
                assert_eq!(a.hand.to.zoom(), moved, "{said}, and he moved");
                // The temporary fallback may already look exactly like the overview.
                // Choosing it explicitly must still cancel the pending preview.
                let mut a = close();
                held(&mut a);
                settle(&mut a);
                a.zoom_level(0, None);
                settle(&mut a);
                held(&mut a);
                settle(&mut a);
                arrive(&mut a, &map(true, ALL), &[]);
                settle(&mut a);
                assert_eq!((a.steer.panel, a.picked, a.tree.pair), (None, None, None),
                    "{said}, explicit overview wins when records return");
                // Back to it while it's held back, from the Overview.
                let mut a = close();
                a.everything();
                settle(&mut a);
                held(&mut a);
                settle(&mut a);
                a.go_back();
                settle(&mut a);
                assert_eq!(out(&a), (false, true), "{said}, and then Back");
                arrive(&mut a, &map(true, ALL), &[]);
                settle(&mut a);
                assert_eq!((sees(&a), picked(&a)), ((true, true, true), was.4), "{said}: Back, and it came back");
            }
        }
    }

    /// Names held back for a moment take cards away, and the view with them. When they return it's where he had it, in the
    /// Overview and inside a project, however long it took. If he moved it meanwhile, it stays where he put it.
    #[test]
    fn names_held_back_for_a_moment_leave_the_view_where_it_was() {
        let settle = |a: &mut App| { a.now += 5000.; a.hand.go(a.now) };
        let mut m = map(true, ALL);
        let mut v = m.things.iter().cloned().collect::<Vec<_>>();
        let of = |id: &str| v.iter().find(|t| t.id == id).unwrap().clone();
        let (project, chat) = (of(GARDEN), of(CHAT));
        for p in 0..9 {
            v.push(Thing { id: format!("project:p{p}"), name: format!("Made-up project {p}"), ..project.clone() });
            for c in 0..=p % 4 { v.push(Thing { id: format!("chat:p{p}-{c}"), name: format!("Made-up chat {p} {c}"), parent: Some(format!("project:p{p}")), ..chat.clone() }) }
        }
        m.things = v.into();
        let at = |a: &App| (a.hand.to.origin, a.hand.to.zoom(), a.tree.pair, a.tree.overview);
        type Held = fn(&mut App);
        let (mut views, mut lost) = (0, vec![]);
        for held in [without_t3 as Held, names_withheld, settings_unreadable] {
            for inside in [false, true] {
                let mut a = open();
                arrive(&mut a, &m, &[]);
                if inside { let i = a.tree.find(key("project:p7")).unwrap(); a.visit(i) } else { a.everything() }
                settle(&mut a);
                let start = a.hand.to;
                let cards = a.tree.shown.iter().map(|&i| a.tree.nodes[i as usize].r).collect::<Vec<_>>();
                // As it opens, and then with each card in the middle, near and far.
                let look = cards.iter().flat_map(|r| [0.7, 1.3, 2.].map(|z| Some((Point::new(r.x + r.w / 2., r.y + r.h / 2.), z)))).chain([None]);
                for place in look {
                    match place { Some((p, z)) => a.look_at(p, start.zoom() * z), None => { a.hand = Hand::new(start) } }
                    settle(&mut a);
                    let was = at(&a);
                    for _ in 0..2 { held(&mut a); settle(&mut a) }
                    arrive(&mut a, &m, &[]);
                    settle(&mut a);
                    views += 1;
                    if at(&a) != was { lost.push((inside, place.map(|p| p.1), was, at(&a))) }
                }
                // He moves it while they're gone.
                held(&mut a);
                settle(&mut a);
                a.zoom_by(true);
                settle(&mut a);
                let moved = a.hand.to.zoom();
                arrive(&mut a, &m, &[]);
                settle(&mut a);
                assert_eq!(a.hand.to.zoom(), moved, "inside a project {inside}, and he moved it");
            }
        }
        assert!(views > 100, "{views}");
        assert!(lost.is_empty(), "{} of {views} views moved, such as {:?}", lost.len(), lost.iter().take(4).collect::<Vec<_>>());
    }

    /// The project beside the one he's in: the busiest, whether the news came card by card or as a whole map. It isn't swapped
    /// for one that's only newer, nor while he's looking at it, and what he's looking at never moves.
    #[test]
    fn the_project_beside_his_is_the_busiest_and_holds_still() {
        use crate::tree::{Says, State};
        let mut m = map(true, ALL);
        let mut v = m.things.iter().cloned().collect::<Vec<_>>();
        let of = |id: &str| v.iter().find(|t| t.id == id).unwrap().clone();
        let more = ["pond", "shed", "wall"].map(|id| Thing { id: format!("project:{id}"), name: format!("Made-up {id}"), ..of(GARDEN) });
        let chats = ["pond", "shed", "wall"].map(|id| Thing { id: format!("chat:{id}"), name: format!("Made-up chat {id}"), parent: Some(format!("project:{id}")), ..of(CHAT) });
        v.extend(more);
        v.extend(chats);
        m.things = v.into();
        // What each of the three is doing, and when it last did something.
        let tree = |now: [(State, i64); 3]| {
            let mut t = crate::load::grow(&m, &mut Default::default());
            for (id, (state, time)) in ["pond", "shed", "wall"].iter().zip(now) {
                let [p, c] = ["project", "chat"].map(|k| t.find(key(&format!("{k}:{id}"))).unwrap() as usize);
                (t.nodes[c].state, t.nodes[c].time, t.nodes[p].time) = (state, time, time);
            }
            t.heat();
            t
        };
        use State::{Quiet, Waiting, Working};
        for whole in [false, true] {
            let send = |a: &mut App, now| {
                let t = tree(now);
                if whole { let f = Finder::new(&t); a.arrive(t, f, Trust { live: true, ..crate::load::trust(&m) }); return }
                let (cards, _) = t.news(&a.tree).expect("only what cards say");
                a.say(cards.iter().map(|&i| Says::of(i, &t.nodes[i as usize])), a.trust.clone());
            };
            let beside = |a: &App| {
                let v: Vec<_> = a.tree.shown.iter().map(|&i| &a.tree.nodes[i as usize]).filter(|n| n.kind == Kind::Project).map(|n| n.name.clone()).collect();
                assert_eq!((v.len(), &*v[0]), (2, "Made-up project:garden"), "whole {whole}: {v:?}");
                v[1].trim_start_matches("Made-up ").to_string()
            };
            let start = |now| {
                let mut a = open();
                a.resize(1700, 900);
                let t = tree(now);
                let f = Finder::new(&t);
                a.arrive(t, f, Trust { live: true, ..crate::load::trust(&m) });
                let i = a.tree.find(key(GARDEN)).unwrap();
                a.visit(i);
                a.now += 5000.; a.hand.go(a.now);
                a
            };
            let mut a = start([(Quiet, 10), (Working, 20), (Working, 30)]);
            assert_eq!(beside(&a), "wall", "the newest of the two at work");
            let spot = |a: &App| { let i = a.tree.find(key(GARDEN)).unwrap(); a.hand.to.to_screen(a.tree.nodes[i as usize].r.origin()) };
            let at = spot(&a);
            // The two take turns to write. Nothing is swapped, however often.
            for n in 0..6 {
                send(&mut a, [(Quiet, 10), (Working, 40 + n * 20), (Working, 30 + n * 20)]);
                assert_eq!(beside(&a), "wall", "whole {whole}: only newer");
                assert_eq!(spot(&a), at);
            }
            // One waits for him, and the one that was there goes quiet.
            send(&mut a, [(Waiting, 300), (Working, 200), (Working, 210)]);
            assert_eq!(beside(&a), "pond", "whole {whole}: busier");
            assert_eq!(spot(&a), at, "whole {whole}: his own project moved");
            send(&mut a, [(Quiet, 310), (Working, 200), (Quiet, 320)]);
            assert_eq!(beside(&a), "shed", "whole {whole}: the one that was there went quiet");
            // He's picked the one beside his, or can see nothing else. It stays, and doesn't move.
            for pick in [true, false] {
                let mut a = start([(Quiet, 10), (Quiet, 20), (Working, 30)]);
                let wall = a.tree.find(key("project:wall")).unwrap();
                let r = a.tree.nodes[wall as usize].r;
                if pick { a.pick(Some(wall)) } else { a.pick(None); a.hand = crate::hand::Hand::new(Camera::unsnapped(Point::new(r.x - 20., r.y - 20.), 2.5)) }
                assert!(a.looks_beside(), "pick {pick}: he isn't looking at it, so this shows nothing");
                let was = a.hand.to.to_screen(r.origin());
                send(&mut a, [(Waiting, 300), (Quiet, 20), (Quiet, 40)]);
                assert_eq!(beside(&a), "wall", "whole {whole}, pick {pick}: swapped while he looked at it");
                let wall = a.tree.find(key("project:wall")).unwrap();
                assert_eq!(a.hand.to.to_screen(a.tree.nodes[wall as usize].r.origin()), was, "whole {whole}, pick {pick}");
                // Once he looks away, the next news puts the busiest there.
                a.pick(None);
                a.hand = crate::hand::Hand::new(a.whole());
                send(&mut a, [(Waiting, 330), (Quiet, 20), (Quiet, 40)]);
                assert_eq!(beside(&a), "pond", "whole {whole}, pick {pick}: he's looked away");
            }
            // One he may not see goes at once, even while he looks at it.
            let mut a = start([(Quiet, 10), (Quiet, 20), (Working, 30)]);
            let wall = a.tree.find(key("project:wall")).unwrap();
            a.pick(Some(wall));
            arrive(&mut a, &m, &["project:wall"]);
            assert_ne!(beside(&a), "wall");
        }
        // Boat is in another area. It comes first only when it's as busy, and it doesn't take the place of one at work.
        let mut v = m.things.iter().cloned().collect::<Vec<_>>();
        let of = |id: &str| v.iter().find(|t| t.id == id).unwrap().clone();
        let boat = [Thing { id: "tools".into(), name: "Made-up tools".into(), ..of("projects") }, Thing { id: "project:boat".into(), name: "Made-up boat".into(), parent: Some("tools".into()), ..of(GARDEN) },
            Thing { id: "chat:boat".into(), name: "Made-up chat boat".into(), parent: Some("project:boat".into()), ..of(CHAT) }];
        v.extend(boat);
        m.things = v.into();
        let tree = |wall: State, boat: State| {
            let mut t = crate::load::grow(&m, &mut Default::default());
            for (id, state) in [("pond", Quiet), ("shed", Quiet), ("wall", wall), ("boat", boat)] { let c = t.find(key(&format!("chat:{id}"))).unwrap(); t.nodes[c as usize].state = state }
            t.heat();
            t
        };
        for (first, wall, boat, then) in [("boat", Quiet, Quiet, "boat"), ("wall", Working, Quiet, "wall"), ("wall", Working, Working, "wall"), ("wall", Working, Waiting, "boat"), ("boat", Quiet, Working, "boat")] {
            let mut a = open();
            a.resize(1700, 900);
            let send = |a: &mut App, t: Tree| { let f = Finder::new(&t); a.arrive(t, f, Trust { live: true, ..crate::load::trust(&m) }) };
            send(&mut a, tree(if first == "wall" { Working } else { Quiet }, Quiet));
            let [garden, other] = [GARDEN, "project:boat"].map(|k| a.tree.find(key(k)).unwrap());
            assert_ne!(a.tree.nodes[garden as usize].par, a.tree.nodes[other as usize].par, "boat isn't in another area, so this shows nothing");
            a.visit(garden);
            let beside = |a: &App| a.tree.beside.map(|k| a.tree.nodes[a.tree.find(k).unwrap() as usize].name.trim_start_matches("Made-up ").to_string()).unwrap();
            assert_eq!(beside(&a), first);
            send(&mut a, tree(wall, boat));
            assert_eq!(beside(&a), then, "wall {wall:?}, boat {boat:?}");
        }
        // Boat is finished, and all three in his own area are at work. He goes in, and the news comes after that.
        for at_first in [Working, Quiet] {
            let three = |state: State| { let mut t = tree(state, Quiet); for id in ["pond", "shed"] { let c = t.find(key(&format!("chat:{id}"))).unwrap(); t.nodes[c as usize].state = state } t.heat(); t };
            let mut a = open();
            a.resize(1700, 900);
            for (n, t) in [three(at_first), three(Working)].into_iter().enumerate() {
                let f = Finder::new(&t);
                a.arrive(t, f, Trust { live: true, ..crate::load::trust(&m) });
                if n == 0 { a.visit(a.tree.find(key(GARDEN)).unwrap()) }
            }
            let there = a.tree.beside.unwrap();
            assert!(["wall", "pond", "shed"].iter().any(|id| there == key(&format!("project:{id}"))), "boat, which is finished, is beside his");
        }
        // With both at work from the start, it's the one from the other area.
        let mut a = open();
        a.resize(1700, 900);
        let t = tree(Working, Working);
        let f = Finder::new(&t);
        a.arrive(t, f, Trust { live: true, ..crate::load::trust(&m) });
        a.visit(a.tree.find(key(GARDEN)).unwrap());
        assert_eq!(a.tree.beside, Some(key("project:boat")));
    }

    /// A name he typed at the side goes when it turns private, and so does the copy Back and Forward would bring up. Any
    /// other word he typed stays.
    #[test]
    fn a_private_name_leaves_the_box_at_the_side() {
        type Gone = (&'static str, fn(&mut App));
        let ways: &[Gone] = &[("one chat", |a| arrive(a, &map(true, ALL), &[CHAT])), ("its project", |a| arrive(a, &map(true, ALL), &[GARDEN])), ("all names", names_withheld), ("no settings", settings_unreadable), ("no T3", without_t3)];
        let set = |a: &mut App, q: &str| { a.steer.sidebar.query = q.into(); a.sidebar_changed() };
        for (how, gone) in ways {
            for q in ["Made-up chat:pc:1", "CHAT:PC:1", "chat:pc garden"] {
                let mut a = open();
                a.steer.compact = true;
                set(&mut a, q);
                let i = a.tree.find(key(GARDEN)).unwrap();
                a.visit(i); a.visit(i); a.go_back();
                assert!(a.steer.back.iter().any(|p| p.sidebar.query == q) && a.can_go_ahead(), "no copy to bring up, so this shows nothing");
                arrive(&mut a, &map(true, ALL), &[]);
                assert_eq!(a.steer.sidebar.query, q, "nothing turned private");
                gone(&mut a);
                assert_eq!((a.steer.sidebar.query.as_str(), a.tree.sidebar.query.as_str()), ("", ""), "{how}: {q}");
                a.go_ahead(); assert_eq!(a.steer.sidebar.query, "", "{how}, Forward: {q}");
                while a.can_go_back() { a.go_back(); assert_eq!(a.steer.sidebar.query, "", "{how}, Back: {q}") }
            }
        }
        // The file of a chat that turned private can be gone with it.
        let mut a = open();
        let mut t = a.tree.clone();
        let i = t.find(key(CHAT)).unwrap();
        t.add(i, "file:plans", crate::tree::What::File, Kind::File, "plans.md".into(), 40.);
        let finder = Finder::new(&t);
        a.arrive(t, finder, Trust { live: true, ..Default::default() });
        set(&mut a, "plans");
        arrive(&mut a, &map(true, ALL), &[CHAT]);
        assert_eq!(a.steer.sidebar.query, "");
        // His own words, with no private name in them, stay. So do the ones for a chat that's only finished and gone.
        for (q, hide, left) in [("root:shed", &[CHAT][..], ALL), ("Made-up chat:pc:2", &[][..], &[CHAT][..])] {
            let mut a = open();
            set(&mut a, q);
            arrive(&mut a, &map(true, left), hide);
            assert_eq!(a.steer.sidebar.query, q);
        }
    }

    #[test]
    fn hidden_project_forgets_alias_filters_and_search_history_only() {
        let mut a = open();
        let i = a.tree.find(key(GARDEN)).unwrap();
        let mut tree = a.tree.clone();
        tree.nodes[i as usize].link = Some(crate::project_links::sample_link());
        a.arrive(tree.clone(), Finder::new(&tree), Trust { live:true, ..Default::default() });
        a.steer.sidebar.query = "Summer Wind".into();
        a.typed("night garden");
        assert!(a.steer.hits.contains(&i));
        let mut saved = a.place();
        saved.typed = "Orchard".into();
        saved.hit = Some(key("root:shed"));
        saved.sidebar.query = "Copper Studio".into();
        a.steer.back.push(saved.clone());
        a.steer.library_back = Some((0,saved.clone()));
        saved.typed = "shed".into();
        saved.sidebar.query = "unrelated".into();
        a.steer.ahead.push(saved);
        arrive(&mut a, &map(true, ALL), &[GARDEN]);
        assert!(a.steer.typed.is_empty() && a.steer.sidebar.query.is_empty());
        for p in [a.steer.back.last().unwrap(), &a.steer.library_back.as_ref().unwrap().1] {
            assert!(p.sidebar.query.is_empty() && p.typed.is_empty() && p.hit.is_none());
        }
        let kept = a.steer.ahead.last().unwrap();
        assert_eq!((kept.typed.as_str(), kept.sidebar.query.as_str()), ("shed","unrelated"));
        assert!(!a.finder.find("Orchard").contains(&i));
    }

    #[test]
    fn same_project_title_opens_the_newest_matching_machine() {
        use crate::tree::What;
        let mut a = open();
        let mut t = a.tree.clone();
        let local = t.find(key(GARDEN)).unwrap();
        let l = t.add(0, "laptop", What::Area, Kind::Area, "Laptop".into(), 180.);
        let copy = t.add(l, "laptop:demo:fern", What::Project, Kind::Project, "Fern".into(), 180.);
        t.nodes[local as usize].name = "Fern".into();
        t.nodes[local as usize].time = 1;
        t.nodes[copy as usize].time = 2;
        t.nodes[l as usize].usual = true;
        t.heat();
        let f = Finder::new(&t);
        a.arrive(t, f, Trust { live:true, ..Default::default() });
        a.typed("Fern");
        assert_eq!(a.steer.hits, [copy, local]);
        a.go_to_hit();
        assert!(a.steer.laptop);
        assert_eq!(a.picked, Some(copy));
    }

    #[test]
    fn show_on_map_temporarily_reveals_the_quiet_project() {
        let mut a = open();
        a.key("m", false, false, false);
        let garden = a.tree.find(key(GARDEN)).unwrap();
        assert!(!a.tree.shown.contains(&garden));
        a.go_to(garden); // The Library's Show on the map action.
        assert!(a.tree.shown.contains(&garden));
        assert_eq!(a.picked, Some(garden));
        let at = a.hand.to.to_screen(a.tree.nodes[garden as usize].r.origin());
        arrive(&mut a, &map(true, ALL), &[]);
        assert_eq!(a.hand.to.to_screen(a.tree.nodes[garden as usize].r.origin()), at);
        a.pick(None);
        assert_eq!(a.tree.shown, [0]);
        a.go_back();
        assert_eq!(a.tree.shown, [0]);
        a.go_ahead();
        assert_eq!(a.tree.shown, [0]);
        a.look_for();
        a.typed("garden");
        a.go_to_hit();
        assert!(a.tree.shown.contains(&garden));
        a.key(&slint::SharedString::from(slint::platform::Key::Escape), false, false, false);
        assert_eq!(a.tree.shown, [0]);
    }

    #[test]
    fn timeline_uses_current_names_and_distinguishes_two_stretches_in_a_chat() {
        use crate::day::{Day,Span,board};
        let mut a=open();
        let now=crate::load::now();
        let d=Arc::new(Day { start:now-86400, spans:vec![
            Span { chat:key(CHAT),from:now-3000,until:Some(now-2700) },
            Span { chat:key(CHAT),from:now-900,until:Some(now-400) },
            Span { chat:key(ALL[1]),from:now-800,until:None },
        ]});
        a.steer.day=Some(d.clone());
        let b=board(&a,&d,now).unwrap();
        assert_eq!((b.lines.len(),b.rows.len()),(1,3));
        assert_ne!(b.rows[0].key,b.rows[1].key);
        assert!(b.rows[2].y>b.rows[1].y);
        a.happening(true);
        a.step_activity(1);
        assert_eq!(a.steer.current,Some(b.rows[1].key));
        a.visit_activity(None);
        assert_eq!(picked(&a),Some(key(CHAT)));
        a.go_back();
        a.step_activity(1);
        a.visit_activity(None);
        assert_eq!(picked(&a),Some(key(ALL[1])));
        arrive(&mut a,&map(true,ALL),&[CHAT]);
        assert_eq!(board(&a,&d,now).unwrap().rows.len(),1);
        arrive(&mut a,&map(true,ALL),&[GARDEN]);
        assert!(board(&a,&d,now).is_none());
    }

    #[test]
    fn activity_returns_to_the_right_row_across_a_refresh() {
        use crate::tree::State;
        let mut a = open();
        let mut t = a.tree.clone();
        let (one, two) = (t.find(key(CHAT)).unwrap(), t.find(key(ALL[1])).unwrap());
        t.nodes[one as usize].state = State::Working;
        t.nodes[two as usize].state = State::Waiting;
        let trust = crate::load::Trust { live: true, ..Default::default() };
        a.arrive(t.clone(), Finder::new(&t), trust.clone());
        a.key("h", false, false, false);
        assert_eq!(a.steer.current, Some(key(ALL[1])));
        a.step_activity(1);
        t.nodes[one as usize].state = State::Waiting;
        t.nodes[two as usize].state = State::Working;
        a.arrive(t.clone(), Finder::new(&t), trust);
        a.visit_activity(None);
        assert_eq!(a.picked, Some(one));
        assert!(!a.steer.happening);
        a.go_back();
        assert!(a.steer.happening);
        assert_eq!(a.steer.current, Some(key(CHAT)));
        a.trust.live = false;
        a.visit_activity(None);
        assert!(a.steer.happening);
    }

    #[test]
    fn switching_machines_keeps_the_copy_separate_and_search_can_cross_back() {
        use crate::tree::{Kind, What};
        let mut a = open();
        let mut t = a.tree.clone();
        let l = t.add(0, "laptop", What::Area, Kind::Area, "Laptop".into(), 180.);
        t.nodes[l as usize].usual = true;
        t.nodes[l as usize].time = 123;
        let p = t.add(l, "laptop:test:p", What::Project, Kind::Project, "Test copy".into(), 180.);
        a.arrive(t.clone(), Finder::new(&t), a.trust.clone());
        assert!(!a.tree.shown.contains(&l));
        a.key("l", false, false, false);
        assert_eq!(a.tree.shown, [l,p]);
        assert_eq!(a.side().len(), 2);
        a.arrive(t.clone(), Finder::new(&t), a.trust.clone());
        assert_eq!(a.tree.shown, [l,p]);
        a.go_to(t.find(key(GARDEN)).unwrap());
        assert!(!a.steer.laptop);
        assert!(a.tree.shown.contains(&a.picked.unwrap()));
        a.go_back();
        assert_eq!(a.tree.shown, [l,p]);
    }

    #[test]
    fn active_paths_are_rebuilt_on_status_only_changes() {
        let mut a = open();
        let mut t = a.tree.clone();
        let one = t.find(key(CHAT)).unwrap();
        let two = t.find(key(ALL[1])).unwrap();
        let parent = t.nodes[one as usize].par;
        if t.nodes[parent as usize].open { a.toggle(parent) }
        assert!(!a.tree.nodes[parent as usize].open);
        a.key("m", false, false, false);
        let update = |a: &mut App, t: &mut Tree, i: u32, state| {
            t.nodes[i as usize].state = state;
            let changed = crate::tree::Says::of(i, &t.nodes[i as usize]);
            assert!(a.say(std::iter::once(changed), a.trust.clone()));
        };
        update(&mut a, &mut t, one, crate::tree::State::Working);
        let mut path = t.path_up(one);
        path.reverse();
        assert_eq!(a.tree.shown, path);
        a.go_to(one);
        let at = a.hand.to.to_screen(a.tree.nodes[one as usize].r.origin());
        update(&mut a, &mut t, two, crate::tree::State::Waiting);
        assert!(a.tree.shown.contains(&two));
        assert_eq!(a.hand.to.to_screen(a.tree.nodes[one as usize].r.origin()), at);
        a.pick(None);
        update(&mut a, &mut t, one, crate::tree::State::Asked);
        assert!(!a.tree.shown.contains(&one));
        update(&mut a, &mut t, two, crate::tree::State::Failed);
        assert_eq!(a.tree.shown, [0]);
        a.key("m", false, false, false);
        assert!(!a.tree.nodes[t.nodes[one as usize].par as usize].open);
    }

    #[test]
    fn a_pick_comes_back_after_t3_was_missing() {
        let mut a = open();
        for id in [GARDEN, CHAT] {
            choose(&mut a, id);
            without_t3(&mut a);
            assert_eq!(picked(&a), None);
            // A second map without T3 doesn't lose it, and doesn't bring it back.
            without_t3(&mut a);
            assert_eq!(picked(&a), None);
            arrive(&mut a, &map(true, ALL), &[]);
            assert_eq!(picked(&a), Some(key(id)), "{id}");
        }
    }
    #[test]
    fn a_pick_comes_back_after_its_name_was_withheld() {
        let mut a = open();
        for (n, gone) in [names_withheld, settings_unreadable].into_iter().enumerate() {
            choose(&mut a, CHAT);
            gone(&mut a);
            assert_eq!(picked(&a), None);
            // What really follows a changed rule with T3 closed: first the hidden cards, then a map without any of T3.
            if n == 0 { without_t3(&mut a); assert_eq!(picked(&a), None) }
            arrive(&mut a, &map(true, ALL), &[]);
            assert_eq!(picked(&a), Some(key(CHAT)), "{n}");
        }
    }
    /// The first opening after an update has the saved map without its names, and puts back where he was on that.
    #[test]
    fn a_pick_comes_back_after_opening_without_names() {
        for (hidden, waits) in [(&[][..], true), (&[CHAT][..], true), (&[][..], false)] {
            let mut a = open();
            choose(&mut a, CHAT);
            let place = a.place();
            names_withheld(&mut a);
            a.pick(None);
            a.put_back(place, false, waits);
            assert_eq!((picked(&a), a.lost), (None, waits.then_some(key(CHAT))));
            arrive(&mut a, &map(true, ALL), hidden);
            assert_eq!((picked(&a), a.lost), ((waits && hidden.is_empty()).then_some(key(CHAT)), None));
        }
    }
    /// Hidden by the rule that changed, or gone from the records: the full map settles it for good.
    #[test]
    fn a_pick_that_is_hidden_now_stays_gone() {
        let mut a = open();
        for gone in [without_t3, names_withheld] {
            for left in [ALL, &["chat:pc:2"]] {
                choose(&mut a, CHAT);
                gone(&mut a);
                assert_eq!(a.lost, Some(key(CHAT)));
                arrive(&mut a, &map(true, left), if left == ALL { &[CHAT] } else { &[] });
                assert_eq!((picked(&a), a.lost), (None, None));
                arrive(&mut a, &map(true, ALL), &[]);
                assert_eq!(picked(&a), None, "allowed again later, and not his pick any more");
            }
        }
    }
    #[test]
    fn a_newer_pick_wins() {
        let mut a = open();
        for gone in [without_t3, names_withheld] {
            choose(&mut a, CHAT);
            gone(&mut a);
            assert_eq!(a.lost, Some(key(CHAT)));
            choose(&mut a, "root:shed");
            arrive(&mut a, &map(true, ALL), &[]);
            assert_eq!(picked(&a), Some(key("root:shed")));
            // And picking nothing is a choice too.
            choose(&mut a, CHAT);
            gone(&mut a);
            choose(&mut a, "root:shed");
            a.pick(None);
            arrive(&mut a, &map(true, ALL), &[]);
            assert_eq!(picked(&a), None);
        }
    }
    /// Escape and a click on nothing let go of a pick, so they let go of one that's waiting to come back, too. What Escape
    /// closes first, it closes first here as well, and the pick still waits.
    #[test]
    fn letting_go_while_its_away_counts() {
        let mut a = open();
        let escape = slint::SharedString::from(slint::platform::Key::Escape);
        for gone in [without_t3, names_withheld] {
            for click in [false, true] {
                choose(&mut a, CHAT);
                gone(&mut a);
                let steps = a.steer.back.len();
                if click {
                    let p = (0..800).step_by(20).flat_map(|y| (0..1040).step_by(20).map(move |x| Point::new(x as f32, y as f32))).find(|p| a.under(*p).is_none() && a.knob_at(*p).is_none()).expect("somewhere with nothing on it");
                    a.click(p);
                } else { assert!(a.key(&escape, false, false, false)) }
                assert_eq!((picked(&a), a.lost, a.steer.back.len()), (None, None, steps));
                arrive(&mut a, &map(true, ALL), &[]);
                assert_eq!(picked(&a), None, "click {click}");
            }
            for first in 0..4 {
                choose(&mut a, CHAT);
                gone(&mut a);
                match first {
                    0 => a.steer.said = Some(("Made up".into(), false)),
                    1 => a.look_for(),
                    2 => a.steer.peek = Some(key("root:shed")),
                    _ => { let i = a.tree.find(key("root:shed")).unwrap(); a.steer.menu = Some(crate::steer::Menu { card: i, at: Point::default(), on: 0, items: vec![] }) }
                }
                assert!(a.key(&escape, false, false, false));
                assert!(a.steer.said.is_none() && !a.steer.finding && a.steer.peek.is_none() && a.steer.menu.is_none());
                assert_eq!(a.lost, Some(key(CHAT)), "{first}");
                arrive(&mut a, &map(true, ALL), &[]);
                assert_eq!(picked(&a), Some(key(CHAT)), "{first}");
            }
        }
    }
}

#[cfg(test)]
mod small {
    use super::*;
    use crate::tree::{Kind, NONE, What};

    fn with(projects: usize) -> App {
        let mut t = Tree::default();
        let pc = t.add(NONE, "pc", What::Pc, Kind::Pc, "This PC".into(), 250.);
        for i in 0..projects { t.add(pc, &format!("p{i}"), What::Project, Kind::Project, format!("Project {i}"), 0.); }
        t.nodes[pc as usize].usual = projects > 0;
        let card = crate::gpu::Card::open();
        let finder = Finder::new(&t);
        App::new(Gpu::new(&card.device, &card.queue, (1040, 800)), t, finder, Default::default(), Arc::new(|| {}))
    }
    /// How much of the small map has a card on it, out of 100.
    fn covered(a: &App) -> usize {
        let p = a.mini_picture().to_rgba8().unwrap();
        p.as_slice().iter().filter(|p| p.a > 0).count() * 100 / p.as_slice().len()
    }

    #[test]
    fn one_card_alone_stays_a_small_block() {
        let one = with(0);
        assert_eq!(one.tree.shown.len(), 1);
        assert!(covered(&one) < 5, "{}% of it is white", covered(&one));
        // It's in the middle, and what's in the window goes around it.
        let ((k, o), r, v) = (one.mini(), one.tree.nodes[0].r, one.view());
        let at = ((r.x + r.w / 2. - o.x) * k, (r.y + r.h / 2. - o.y) * k);
        assert!((at.0 - MINI.0 / 2.).abs() < 1. && (at.1 - MINI.1 / 2.).abs() < 1., "{at:?}");
        assert!(v[0] >= 0. && v[1] >= 0. && v[0] + v[2] <= MINI.0 && v[1] + v[3] <= MINI.1, "{v:?}");
        // A whole map still takes all the room there is.
        let many = with(60);
        assert_eq!(many.tree.shown.len(), 61);
        let (k, b) = (many.mini().0, many.tree.bounds);
        assert!((b.w * k - (MINI.0 - 16.)).abs() < 0.5 || (b.h * k - (MINI.1 - 16.)).abs() < 0.5, "{} x {} at {k}", b.w, b.h);
    }
}
