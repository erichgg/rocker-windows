//! Getting about without dragging: search, back and forward, everything at once, folding, who's waiting, and the
//! right-click menu. Nothing here draws. It moves the camera, folds the tree, and says what the window should show.

use crate::app::App;
use crate::open::{Act, acts};
use crate::tree::{Kind, State, Tree, What};
use crate::{Camera, Point};
use std::collections::HashMap;
use std::rc::Rc;

/// Somewhere he's been: the view, what was folded, what was picked, and the search, all as they were. The view hangs
/// from a card, so it's the same place even if the tree grew in the meantime.
#[derive(Clone, PartialEq, Debug)]
pub struct Place { pub borrowed: bool, pub panel: Option<i32>, pub sidebar: crate::sidebar::Sidebar, pub compact: bool, pub pair: Option<u64>, pub light: bool, pub laptop: bool, pub happening: bool, pub current: Option<u64>, pub moving: bool, pub cam: Camera, pub near: Option<(u64, Point)>, pub over: Rc<HashMap<u64, bool>>, pub picked: Option<u64>, pub finding: bool, pub typed: String, pub hit: Option<u64>, pub lent: Vec<u64>, pub peek: Option<u64>, pub all: bool, pub way: Vec<u64> }

#[derive(Default)]
pub struct Steer {
    /// Details (2) or Read (3) was explicitly opened on the selected card.
    pub panel: Option<i32>,
    pub sidebar: crate::sidebar::Sidebar,
    pub compact: bool,
    pub pair: Option<u64>,
    pub moving: bool,
    pub laptop: bool,
    pub happening: bool,
    pub current: Option<u64>,
    pub problems: Vec<u32>,
    pub day: Option<std::sync::Arc<crate::day::Day>>,
    // Keep the route to a filtered pick visible until it's released. Don't change the user's folds.
    pub(crate) borrowed: bool,
    pub(crate) back: Vec<Place>,
    pub(crate) ahead: Vec<Place>,
    // Session only. Keep the ordinary camera, pick, and folds in the normal map history.
    pub(crate) library_back: Option<(usize, Place)>,
    /// Where he was before he asked to see everything.
    pub before: Option<Place>,
    /// He's looking at everything and hasn't moved since, so the view follows the tree as it grows.
    pub all: bool,
    /// Explicit Fit follows the whole tree, even on a subsequent resize.
    fitted: bool,
    pub finding: bool,
    pub typed: String,
    pub hits: Vec<u32>,
    pub hit: usize,
    /// Branches a search opened. They fold again when it moves on.
    lent: Vec<u64>,
    pub menu: Option<Menu>,
    /// What just happened, and whether it went wrong.
    pub said: Option<(String, bool)>,
    /// A closer look at one card.
    pub peek: Option<u64>,
    #[cfg(test)]
    pub opened: Vec<u64>,
    /// What he did on the opening picture is being done now.
    pub again: bool,
    clicked: Option<Press>,
    /// The press that sent him somewhere. The second of a double-click is a part of it, whatever has slid under the pointer.
    pub(crate) trip: Option<Press>,
    side: Option<Press>,
    toolbar: Option<(f64, bool)>,
}

// A fold already acted on the first press. There is no card to open on the second.
pub(crate) struct Press { pub(crate) at: f64, pub(crate) point: Point, key: Option<u64> }

fn quick(now: f64, at: f64) -> bool {
    // SAFETY: read-only Windows setting, in milliseconds.
    let limit = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() };
    (0. ..=limit as f64).contains(&(now - at))
}

impl Press {
    pub(crate) fn new(at: f64, point: Point) -> Press { Press { at, point, key: None } }
    pub(crate) fn repeats(&self, now: f64, p: Point) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXDOUBLECLK, SM_CYDOUBLECLK};
        // SAFETY: read-only dimensions of the system double-click rectangle.
        let (w, h) = unsafe { (GetSystemMetrics(SM_CXDOUBLECLK), GetSystemMetrics(SM_CYDOUBLECLK)) };
        quick(now, self.at) && (p.x - self.point.x).abs() * 2. <= w as f32 && (p.y - self.point.y).abs() * 2. <= h as f32
    }
}
impl Steer {
    /// The next click is one of its own, not the second of two.
    pub fn apart(&mut self) { (self.clicked, self.side, self.toolbar, self.trip) = (None, None, None, None) }
    /// This click marked a card, so a second one on it opens that.
    pub(crate) fn marked(&self, now: f64) -> bool { self.clicked.as_ref().is_some_and(|c| c.at == now) }
}

#[derive(Clone)]
pub struct Menu { pub card: u32, pub at: Point, pub items: Vec<Act>, pub on: usize }

pub const ROWS: usize = 9;

impl App {
    pub fn place(&self) -> Place {
        let m = self.hand.to.to_world(self.middle());
        let near = self.tree.shown.iter().map(|i| &self.tree.nodes[*i as usize]).min_by(|a, b| { let f = |r: &crate::Rect| (r.x + r.w / 2. - m.x).hypot(r.y + r.h / 2. - m.y); f(&a.r).total_cmp(&f(&b.r)) }).map(|n| (n.key, n.r.origin()));
        let key = |i: u32| self.tree.nodes[i as usize].key;
        Place { borrowed: self.steer.borrowed, panel: self.steer.panel, sidebar: self.steer.sidebar.clone(), compact: self.steer.compact, pair: self.steer.pair, light: self.light, laptop: self.steer.laptop, happening: self.steer.happening, current: self.steer.current, moving: self.steer.moving, cam: self.hand.to, near, over: self.over.clone(), picked: self.picked.map(key), finding: self.steer.finding, typed: self.steer.typed.clone(), hit: self.steer.hits.get(self.steer.hit).map(|i| key(*i)), lent: self.steer.lent.clone(), peek: self.steer.peek, way: self.picked.map_or(vec![], |i| self.keys_up(i)), all: self.steer.all && (!self.tree.overview || self.steer.fitted) }
    }

    /// Remembers where he is, just before going somewhere else.
    pub(crate) fn leave(&mut self) {
        self.over_card = None;
        let p = self.place();
        if self.steer.back.last() != Some(&p) { self.steer.back.push(p) }
        if self.steer.back.len() > 100 {
            self.steer.back.remove(0);
            self.steer.library_back = self.steer.library_back.take().and_then(|(i,p)|i.checked_sub(1).map(|j|(j,p)));
        }
        self.steer.ahead.clear();
    }

    pub fn can_go_ahead(&self) -> bool { !self.steer.ahead.is_empty() }
    pub fn can_go_back(&self) -> bool { !self.steer.back.is_empty() }

    pub fn side_press(&mut self, i: u32, point: Point) {
        self.steer.clicked = None;
        // One press already visited the project. A second on the same spot
        // mustn't visit a replacement row or add another history entry.
        if self.steer.side.take().is_some_and(|s| s.repeats(self.now, point)) { return }
        if let Some(n) = self.tree.nodes.get(i as usize) {
            self.steer.side = Some(Press { at: self.now, key: Some(n.key), point });
            self.visit(i);
        }
    }

    pub fn toolbar(&mut self, search: bool) {
        if self.steer.toolbar.take().is_some_and(|(t, was)| was == search && quick(self.now, t)) { return }
        self.steer.toolbar = Some((self.now, search));
        if search { self.look_for() } else { self.everything() }
    }

    pub fn dismiss_search(&mut self, over_button: bool) {
        if over_button && self.steer.toolbar.take().is_some_and(|(t, search)| search && quick(self.now, t)) { return }
        self.steer.finding = false;
    }
    pub fn go_to_library_source(&mut self, i: u32) {
        self.go_to(i);
        self.steer.library_back = self.steer.back.last().map(|p|(self.steer.back.len()-1,p.clone()));
    }

    pub fn go_back(&mut self) {
        self.steer.peek = None;
        if let Some(p) = self.steer.back.pop() {
            let here = self.place();
            self.steer.ahead.push(here);
            let return_to_library = self.steer.library_back.as_ref().is_some_and(|(i,at)| *i==self.steer.back.len() && *at==p);
            if self.steer.library_back.as_ref().is_some_and(|(i,_)| *i >= self.steer.back.len()) { self.steer.library_back = None }
            self.restore(p, true);
            if return_to_library { self.to_library=Some(crate::library::Ask::Return) }
        }
    }
    pub fn go_ahead(&mut self) { self.steer.peek = None; if let Some(p) = self.steer.ahead.pop() { let here = self.place(); self.steer.back.push(here); self.restore(p, true) } }

    pub fn restore(&mut self, p: Place, glide: bool) { self.put_back(p, glide, self.saved.is_some() && crate::save::names_held() != 0) }
    pub(crate) fn put_back(&mut self, p: Place, glide: bool, held: bool) {
        // Names can be held back just now. Then it's kept, for when they return.
        let kept = (self.trust.no_records || self.trust.no_privacy).then(|| p.clone());
        self.over_card = None;
        self.still_point();
        self.steer.menu = None;
        self.steer.laptop = p.laptop;
        self.steer.happening = p.happening;
        self.steer.current = p.current;
        self.steer.moving = p.moving;
        self.steer.sidebar = p.sidebar;
        self.steer.compact = p.compact;
        self.steer.pair = p.pair;
        let picked = p.picked.and_then(|k| self.tree.find(k)).filter(|&i| crate::depth::allowed(&self.tree,i));
        self.mark_pick(picked);
        // A preview can show a file whose project is folded. Restoring it
        // must leave the surrounding map folded at the same position.
        self.steer.borrowed = p.borrowed && picked.is_some() && !p.moving;
        let over = p.over.clone();
        self.fold(|o| *o = over, None);
        // The saved names can be held back, as after an update. The pick waits for a map that has them all checked.
        if held && picked.is_none() { self.lost = p.picked }
        (self.steer.finding, self.steer.typed) = (p.finding, p.typed);
        // A saved search or a history entry may predate the current policy.
        if p.hit.is_some_and(|k| self.tree.find(k).is_none_or(|i| self.tree.nodes[i as usize].hidden))
            || held {
            self.steer.typed.clear();
        }
        self.steer.hits = self.finder.find(&self.steer.typed);
        self.steer.hit = p.hit.and_then(|k| { let i = self.tree.find(k)?; self.steer.hits.iter().position(|h| *h == i) }).unwrap_or(0);
        self.steer.lent = p.lent;
        self.steer.peek = p.peek.filter(|k| self.tree.find(*k).is_some_and(|i| !self.tree.nodes[i as usize].hidden));
        let mut to = p.cam;
        if let Some((k, was)) = p.near {
            if let Some(i) = self.tree.find(k) { let now = self.tree.nodes[i as usize].r.origin(); if self.is_shown(i) { to.origin = Point::new(to.origin.x + now.x - was.x, to.origin.y + now.y - was.y) } }
        }
        if p.all { to = self.whole() }
        if glide { self.fly(to) } else { self.hand = crate::hand::Hand::new(to) }
        self.steer.panel = p.panel;
        self.steer.all = p.all;
        self.steer.fitted = p.all;
        // What he had up close can have turned private since.
        if let Some(k) = p.picked.filter(|_| !held && !p.all && self.up_close() && self.depth_target().is_none()) {
            // It can be out of the map altogether, and then only this place knows what it was in.
            let way = self.tree.find(k).map_or(p.way, |i| self.keys_up(i));
            self.step_out(&way);
            self.unheld = kept.map(|p| crate::app::Unheld { out: true, way, ..self.unheld_at(p, vec![]) });
            if !glide { self.hand = crate::hand::Hand::new(self.hand.to) }
        }
    }

    fn is_shown(&self, i: u32) -> bool { self.tree.included(i) && self.tree.path_up(i).into_iter().skip(1).all(|p| self.tree.nodes[p as usize].open) }

    pub fn filter(&mut self, moving: bool) {
        if self.steer.moving == moving { return }
        self.leave();
        self.steer.moving = moving;
        self.steer.peek = None;
        self.steer.menu = None;
        if !moving && self.picked.is_some() {
            self.steer.borrowed = true;
            self.steer.all = false;
            self.steer.before = None;
            self.reproject();
        } else {
            self.mark_pick(None);
            self.reproject();
            self.everywhere();
        }
    }

    pub fn everywhere(&mut self) {
        self.fly(self.whole());
        self.steer.all = true;
    }

    /// Changes what's folded and lays the tree out again, with one card held still on the screen: the one given, or
    /// the one nearest the middle that's there before and after.
    pub fn fold(&mut self, change: impl FnOnce(&mut Rc<HashMap<u64, bool>>), hold: Option<u32>) {
        self.over_card = None;
        change(&mut self.over);
        let was: Vec<bool> = self.tree.nodes.iter().map(|n| n.open).collect();
        let projected = self.obey();
        if !projected && self.tree.nodes.iter().map(|n| n.open).eq(was) { return }
        let old = self.held(hold.map(|i| self.tree.nodes[i as usize].key));
        self.grown += 1;
        self.lay();
        self.settle(old);
    }

    /// His folds, over the usual ones.
    pub fn obey(&mut self) -> bool {
        let overview = self.steer.compact && !self.steer.moving && !self.steer.laptop && !self.steer.borrowed;
        let pair = self.steer.pair.filter(|&k| !self.steer.moving && !self.steer.laptop && !overview
            && self.tree.find(k).is_some_and(|i| crate::depth::allowed(&self.tree,i)));
        let changed = self.tree.project(self.steer.moving, self.steer.laptop, self.picked)
            || overview != self.tree.overview || pair != self.tree.pair || self.steer.sidebar != self.tree.sidebar;
        self.tree.sidebar = self.steer.sidebar.clone();
        if pair != self.tree.pair { self.tree.beside = None }
        self.tree.pair = pair;
        self.tree.pair_space = self.size.0 / self.scale;
        self.tree.overview = overview;
        for i in 0..self.tree.nodes.len() {
            let has = if self.steer.moving || i == 0 { self.tree.children(i as u32).next().is_some() } else { !self.tree.nodes[i].kids.is_empty() };
            let combined = self.tree.nodes[i].full == Kind::Chat && self.tree.nodes[i].kids.iter().all(|&j| self.tree.nodes[j as usize].full == Kind::File);
            let n = &mut self.tree.nodes[i];
            n.open = has && (self.steer.moving || (!self.steer.compact || n.full != Kind::Project)
                && self.over.get(&n.key).copied().unwrap_or((n.usual || pair.is_some() && matches!(n.full,Kind::Project|Kind::Chat)) && !combined));
        }
        if self.steer.borrowed && let Some(i) = self.picked {
            for p in self.tree.path_up(i).into_iter().skip(1) { self.tree.nodes[p as usize].open = true }
        }
        changed
    }

    /// The cards get their places again.
    pub(crate) fn lay(&mut self) { self.tree.hold = self.looks_beside(); self.tree.layout() }

    /// Whether what he's looking at is the project beside the one he's in: what he picked is in it, or it's all he can see.
    pub(crate) fn looks_beside(&self) -> bool {
        let t = &self.tree;
        let Some(b) = t.beside.and_then(|k| t.find(k)) else { return false };
        if self.picked.is_some_and(|i| t.path_up(i).contains(&b)) { return true }
        let (at, z) = (self.hand.to.origin, self.hand.to.zoom());
        let screen = crate::Rect::new(at.x, at.y, self.size.0 / z, self.size.1 / z);
        let mut seen = t.shown.iter().copied().filter(|&i| t.nodes[i as usize].r.intersects(&screen)).peekable();
        seen.peek().is_some() && seen.all(|i| t.path_up(i).contains(&b))
    }

    /// A status-only update can change the filtered layout without adding or removing any records.
    pub fn reproject(&mut self) -> bool {
        if !self.obey() { return false }
        let old = self.held(None);
        self.grown += 1;
        self.over_card = None;
        self.lay();
        self.settle(old);
        self.follow();
        true
    }

    /// Cards that could be held still, and where they are.
    pub fn held(&self, only: Option<u64>) -> Vec<(u64, Point)> {
        self.tree.shown.iter().map(|i| &self.tree.nodes[*i as usize]).filter(|n| only.is_none_or(|k| k == n.key)).map(|n| (n.key, n.r.origin())).collect()
    }

    /// After a new layout: the camera moves with whichever of those cards is nearest the middle and still there.
    pub fn settle(&mut self, old: Vec<(u64, Point)>) {
        self.over_card = None;
        self.changed += 1;
        let mut seen = vec![false; self.tree.nodes.len()];
        for i in &self.tree.shown { seen[*i as usize] = true }
        let m = self.hand.cam.to_world(self.middle());
        let far = |i, p: &Point| {
            let at = self.hand.to.to_screen(*p);
            if (self.steer.moving || self.steer.borrowed) && Some(i) == self.picked && at.x >= -300. && at.y >= -150. && at.x < self.size.0 && at.y < self.size.1 { -1. }
            else { (p.x - m.x).hypot(p.y - m.y) }
        };
        if let Some((i, from)) = old.into_iter().filter_map(|(k, p)| Some((self.tree.find(k)?, p))).filter(|(i, _)| seen[*i as usize]).min_by(|a, b| far(a.0, &a.1).total_cmp(&far(b.0, &b.1))) {
            let to = self.tree.nodes[i as usize].r.origin();
            self.hand.shift(Point::new(to.x - from.x, to.y - from.y));
        }
    }

    pub fn toggle(&mut self, i: u32) {
        if self.steer.moving { self.go_to(i); return }
        self.leave();
        let (k, to) = { let n = &self.tree.nodes[i as usize]; (n.key, !n.open) };
        if self.steer.borrowed && self.picked.is_some_and(|j| self.tree.path_up(j).contains(&i)) { self.mark_pick(Some(i)) }
        if self.tree.nodes[i as usize].full == Kind::Project { self.steer.compact = false }
        self.steer.lent.retain(|l| *l != k);
        self.steer.all = false;
        self.fold(|o| { Rc::make_mut(o).insert(k, to); }, Some(i));
    }

    pub fn middle(&self) -> Point { Point::new(self.size.0 / 2., self.size.1 / 2.) }

    pub fn zoom_by(&mut self, closer: bool) {
        self.wheel(self.middle(), if closer { 1. } else { -1. });
    }

    fn fly(&mut self, to: Camera) {
        let m = self.middle();
        self.moved();
        self.still_point();
        self.hand.fly(self.now, to, m);
    }

    /// He, or something he asked for, moved the view.
    pub fn moved(&mut self) { self.steer.trip = None; self.over_card = None; self.steer.before = None; self.steer.all = false; self.steer.fitted = false }

    /// While he's looking at everything, the view fits the tree again when some of it no longer does.
    pub fn follow(&mut self) {
        if !self.steer.all { return }
        let (to, b, z) = (self.overview_start(), self.tree.bounds, self.hand.to.zoom());
        let (a, c) = (self.hand.to.to_screen(Point::new(b.x, b.y)), self.hand.to.to_screen(Point::new(b.x + b.w, b.y + b.h)));
        if to.origin == self.hand.to.origin && to.zoom() == z { return }
        if a.x >= 0. && a.y >= 0. && c.x <= self.size.0 && c.y <= self.size.1 && to.zoom() < z * 1.08 { return }
        self.tick();
        let m = self.middle();
        self.hand.fly(self.now, to, m);
    }

    /// At startup keep the PC in view and let a long branch run below the
    /// window. Fit and the wheel can still reach the entire tree.
    pub fn overview_start(&self) -> Camera {
        let fit = self.whole();
        let z = self.scale * 0.82;
        if self.tree.spines.is_empty() || self.steer.fitted || fit.zoom() >= z {
            return fit
        }
        let b = self.tree.bounds;
        let top = (self.size.1 * 0.06).max(66. * self.scale);
        Camera::unsnapped(Point::new(b.x + (b.w - self.size.0 / z) / 2., b.y - top / z), z)
    }

    pub fn whole(&self) -> Camera {
        let b = self.tree.bounds;
        // The buttons sit along the top, 42 high at 100% and 63 at 150%, so nothing starts under them.
        let (top, foot) = ((self.size.1 * 0.04).max(64.).max(58. * self.scale), (self.size.1 * 0.04).max(70. * self.scale));
        let room = (self.size.1 - top - foot).max(1.);
        if self.tree.pair.is_some() {
            let z = ((self.size.0-32.*self.scale)/b.w).clamp(0.8*self.scale,1.08*self.scale);
            return Camera::unsnapped(Point::new(b.x+(b.w-self.size.0/z).min(0.)/2.,b.y-top/z),z)
        }
        let z = if self.tree.overview {
            (self.size.0 * 0.90 / b.w).min(room * 0.92 / b.h).min(self.scale)
        } else {
            (self.size.0 * 0.96 / b.w).min(room / b.h).min(1.)
        };
        Camera::unsnapped(Point::new(b.x + b.w / 2. - self.size.0 / 2. / z, b.y + b.h / 2. - (top + room / 2.) / z), z)
    }

    /// One key shows everything, and the same key goes back to exactly where he was.
    pub fn everything(&mut self) {
        if let Some(p) = self.steer.before.take() { self.leave(); return self.restore(p, true) }
        self.leave();
        let here = self.place();
        // Everything means all of it: nothing stays dim.
        self.pick(None);
        self.steer.compact = true;
        self.steer.pair = None;
        self.fold(|_| {}, None);
        self.fly(self.whole());
        // Until he moves by himself, the same key goes back.
        self.steer.before = Some(here);
        self.steer.fitted = true;
        self.steer.all = true;
    }

    pub fn look_for(&mut self) { self.over_card = None; self.steer.menu = None; self.steer.peek = None; self.steer.finding = true }

    pub fn typed(&mut self, s: &str) {
        self.steer.typed = s.into();
        self.steer.hits = self.finder.find(s);
        self.steer.hit = 0;
    }

    pub fn step_hit(&mut self, by: isize) {
        let n = self.steer.hits.len();
        if n > 0 { self.steer.hit = (self.steer.hit as isize + by).rem_euclid(n as isize) as usize }
    }

    /// Goes to the hit that's marked. If it's in a folded branch, that opens, and folds again when he moves on.
    pub fn go_to_hit(&mut self) {
        let Some(&i) = self.steer.hits.get(self.steer.hit) else { return };
        // A project is shown with what's in it.
        if matches!(self.tree.nodes[i as usize].what, What::Project | What::Area) { self.visit(i) } else { self.go_to(i) }
        // Only now, so Back comes back to the search.
        self.steer.finding = false;
    }

    pub fn go_to(&mut self, i: u32) {
        self.leave();
        self.steer.compact = false;
        // Inside a project every project counts as open. What's shut is only known once he's out of it.
        let inside = self.steer.pair.take().is_some();
        self.steer.happening = false;
        self.steer.peek = None;
        self.switch_root(self.tree.on_laptop(i));
        if self.steer.borrowed || inside { self.steer.borrowed = false; self.fold(|_| {}, None) }
        if !self.steer.moving {
            let back = std::mem::take(&mut self.steer.lent);
            let shut: Vec<u64> = self.tree.path_up(i).into_iter().skip(1).map(|p| &self.tree.nodes[p as usize]).filter(|n| !n.open || back.contains(&n.key)).map(|n| n.key).collect();
            let s = shut.clone();
            self.fold(move |o| { let o = Rc::make_mut(o); for k in back { o.remove(&k); } for k in s { o.insert(k, true); } }, None);
            self.steer.lent = shut;
        }
        self.pick(Some(i));
        let r = self.tree.nodes[i as usize].r;
        let z = if self.hand.to.zoom() < 0.6 { 1. } else { self.hand.to.zoom().min(1.5) };
        self.fly(Camera::unsnapped(Point::new(r.x + r.w / 2. - self.size.0 / 2. / z, r.y + r.h / 2. - self.size.1 / 2. / z), z));
    }

    /// Opens a branch and fits it to the window, for the list at the side. A very wide one is shown from its top.
    pub fn visit(&mut self, i: u32) {
        if i as usize >= self.tree.nodes.len() { return }
        self.go_to(i);
        let n = &self.tree.nodes[i as usize];
        if !self.steer.moving && !n.open && !n.kids.is_empty() {
            let k = n.key;
            self.fold(|o| { Rc::make_mut(o).insert(k, true); }, Some(i));
            self.steer.lent.push(k);
        }
        if self.tree.nodes[i as usize].full == Kind::Project && !self.steer.laptop && !self.steer.moving {
            self.steer.pair = Some(self.tree.nodes[i as usize].key);
            self.fold(|_| {}, Some(i));
            self.fly(self.whole());
            return
        }
        let mut row = vec![i];
        let mut b = self.tree.nodes[i as usize].r;
        while let Some(k) = row.pop() { let n = &self.tree.nodes[k as usize]; b = b.union(&n.r); if n.open { row.extend(self.tree.children(k)) } }
        let fit = ((self.size.0 / b.w).min(self.size.1 / b.h) * 0.9).min(1.);
        let z = fit.max(0.34);
        let r = self.tree.nodes[i as usize].r;
        let x = if b.w * z > self.size.0 { r.x + r.w / 2. } else { b.x + b.w / 2. };
        let y = if b.h * z > self.size.1 { r.y + self.size.1 * 0.42 / z } else { b.y + b.h / 2. };
        self.fly(Camera::unsnapped(Point::new(x - self.size.0 / 2. / z, y - self.size.1 / 2. / z), z));
    }

    pub fn next_hit(&mut self, by: isize) { if self.steer.hits.is_empty() { self.look_for() } else { self.step_hit(by); self.go_to_hit() } }

    /// Whoever waits on him, longest first.
    pub fn count(&mut self) {
        let is = |f: &dyn Fn(&crate::tree::Node) -> bool| (0..self.tree.nodes.len() as u32).filter(|i| f(&self.tree.nodes[*i as usize])).collect::<Vec<u32>>();
        let mut v = is(&|n| n.state == State::Waiting);
        v.sort_by_key(|i| { let n = &self.tree.nodes[*i as usize]; (n.since, n.key) });
        self.at_work = is(&|n| n.state == State::Working && n.what.works());
        self.waiting = v;
        self.steer.problems = is(&|n| n.what == What::Job && n.id.starts_with("scheduled:") && matches!(n.state, State::Failed | State::Missed));
    }

    /// One key goes round everybody at work.
    pub fn next_working(&mut self) {
        let v = &self.at_work;
        if v.is_empty() { self.steer.said = Some(("Nothing is working right now".into(), false)); return }
        let at = self.picked.and_then(|p| v.iter().position(|i| *i == p)).map_or(0, |k| (k + 1) % v.len());
        let to = v[at];
        self.steer.finding = false;
        self.go_to(to);
    }

    /// One key goes to the next one waiting. If nobody is, to the next that asked something and carried on.
    pub fn next_waiting(&mut self) {
        if self.saved.is_some() || !self.trust.live {
            self.steer.said = Some(("Waiting status unavailable until T3 answers".into(), false));
            return
        }
        let mut v = self.waiting.clone();
        if v.is_empty() { v = (0..self.tree.nodes.len() as u32).filter(|i| self.tree.nodes[*i as usize].state == State::Asked).collect() }
        if v.is_empty() { self.steer.said = Some(("Nobody is waiting on you".into(), false)); return }
        let at = self.picked.and_then(|p| v.iter().position(|i| *i == p)).map_or(0, |k| (k + 1) % v.len());
        self.steer.finding = false;
        self.go_to(v[at]);
    }

    /// Where a card sits, for a line in the list.
    pub fn home(&self, i: u32) -> String { home(&self.tree, i) }

    pub fn open_menu(&mut self, p: Point) {
        self.over_card = None;
        self.steer.finding = false;
        self.steer.menu = self.under(p).map(|card| Menu { card, at: p, items: self.acts(card), on: 0 });
    }

    /// What can be done with a card here: the chat it's from is only offered if there is one that opens.
    pub fn acts(&self, i: u32) -> Vec<Act> {
        let n = &self.tree.nodes[i as usize];
        let mut v = acts(n);
        if v.contains(&Act::Parent) && !self.tree.path_up(i).into_iter().skip(1).any(|p| crate::open::link(&self.tree.nodes[p as usize]).is_some()) {
            v.retain(|a| *a != Act::Parent);
            if n.what == What::Session && n.path.is_some() { v.insert(0, Act::Open) }
            v.push(Act::CopyName);
        }
        match crate::library::knows(n).filter(|_| crate::depth::allowed(&self.tree, i)) { Some(crate::library::Ask::Chat(..)) => v.push(Act::Reads), Some(_) => v.push(Act::Library), None => {} }
        v
    }

    pub fn choose(&mut self, k: usize) {
        let Some(m) = self.steer.menu.take() else { return };
        if let Some(a) = m.items.get(k) { self.act(*a, m.card) }
    }

    pub fn act(&mut self, a: Act, i: u32) {
        #[cfg(test)]
        if a == Act::Open { self.steer.opened.push(self.tree.nodes[i as usize].key); return }
        match a {
            Act::Fold => self.toggle(i),
            Act::Everything => self.everything(),
            Act::Library | Act::Reads => {
                self.to_library = self.tree.nodes.get(i as usize).filter(|_|crate::depth::allowed(&self.tree,i)).and_then(crate::library::knows);
                if self.to_library.is_none() { self.steer.said=Some((crate::library::NO_MATCH.into(),true)) }
            }
            Act::Peek => self.steer.peek = Some(self.tree.nodes[i as usize].key),
            Act::Parent => {
                let up = self.tree.path_up(i).into_iter().skip(1).find(|p| crate::open::link(&self.tree.nodes[*p as usize]).is_some());
                match up { Some(p) => self.ask(Act::Open, p), None => self.steer.said = Some(("Nothing on this PC opens it".into(), true)) }
            }
            a => self.ask(a, i),
        }
    }

    /// Every key comes here first. True if it was used; the rest goes to the search box when that's open.
    pub fn key(&mut self, k: &str, ctrl: bool, alt: bool, shift: bool) -> bool {
        use slint::platform::Key;
        let is = |key: Key| k == slint::SharedString::from(key).as_str();
        let low = k.to_ascii_lowercase();
        if ctrl && (low == "f" || low == "k") { self.look_for(); return true }
        if is(Key::F3) { self.next_hit(if shift { -1 } else { 1 }); return true }
        if is(Key::F5) { self.retry(); return true }
        if alt && is(Key::LeftArrow) { self.go_back(); return true }
        if alt && is(Key::RightArrow) { self.go_ahead(); return true }
        if let Some(m) = &mut self.steer.menu {
            let n = m.items.len();
            if is(Key::DownArrow) { m.on = (m.on + 1) % n } else if is(Key::UpArrow) { m.on = (m.on + n - 1) % n }
            else if is(Key::Return) { let on = m.on; self.choose(on) } else if is(Key::Escape) { self.steer.menu = None }
            return true;
        }
        if self.steer.finding {
            if is(Key::DownArrow) { self.step_hit(1) } else if is(Key::UpArrow) { self.step_hit(-1) }
            else if is(Key::PageDown) { self.step_hit(ROWS as isize) } else if is(Key::PageUp) { self.step_hit(-(ROWS as isize)) }
            else if is(Key::Return) { self.go_to_hit() } else if is(Key::Escape) { self.steer.finding = false }
            else { return false }
            return true;
        }
        // While something is held up close, the keys are about that and nothing behind it.
        if let Some(p) = self.steer.peek {
            if is(Key::Escape) || k == " " { self.steer.peek = None }
            else if is(Key::Return) { if let Some(i) = self.tree.find(p) { let a = self.acts(i)[0]; self.act(a, i) } }
            else if ctrl || alt { return false }
            return true;
        }
        if ctrl || alt { return false }
        if low == "t" { self.theme(); return true }
        if low == "l" { self.machine(!self.steer.laptop); return true }
        if low == "h" { self.happening(!self.steer.happening); return true }
        if self.steer.happening {
            if is(Key::Escape) { self.happening(false) }
            else if is(Key::Backspace) { self.go_back() }
            else if is(Key::UpArrow) { self.step_activity(-1) }
            else if is(Key::DownArrow) { self.step_activity(1) }
            else if is(Key::PageUp) { self.step_activity(-6) }
            else if is(Key::PageDown) { self.step_activity(6) }
            else if is(Key::Home) { self.step_activity(isize::MIN) }
            else if is(Key::End) { self.step_activity(isize::MAX) }
            else if is(Key::Return) || k == " " { self.visit_activity(None) }
            else if low == "n" { self.next_waiting() }
            else if low == "w" { self.next_working() }
            else { return false }
            return true
        }
        if is(Key::Backspace) { self.go_back() }
        else if is(Key::Home) || k == "0" { self.everything() }
        else if k == "+" || k == "=" { self.zoom_by(true) }
        else if k == "-" { self.zoom_by(false) }
        else if low == "m" { self.filter(!self.steer.moving) }
        else if low == "n" { self.next_waiting() }
        else if low == "w" { self.next_working() }
        else if k == " " { if let Some(i) = self.picked { self.steer.peek = Some(self.tree.nodes[i as usize].key) } }
        else if is(Key::Return) { if let Some(i) = self.picked { let a = self.acts(i)[0]; self.act(a, i) } }
        else if is(Key::Escape) { if self.steer.said.is_some() { self.steer.said = None } else if self.picked.is_some() { self.leave(); self.pick(None) } else { self.lost = None } }
        else if is(Key::UpArrow) || is(Key::DownArrow) || is(Key::LeftArrow) || is(Key::RightArrow) {
            self.walk(if is(Key::UpArrow) { (0, -1) } else if is(Key::DownArrow) { (0, 1) } else if is(Key::LeftArrow) { (-1, 0) } else { (1, 0) })
        }
        else { return false }
        true
    }

    /// The arrow keys: up to the parent, down to the first child, and along to the next.
    fn walk(&mut self, by: (i32, i32)) {
        let Some(i) = self.picked else { return self.go_to(self.tree.root) };
        let n = &self.tree.nodes[i as usize];
        if i == self.tree.root && by != (0, 1) { return }
        let to = match by {
            (0, -1) => (n.par != crate::tree::NONE).then_some(n.par),
            (0, _) => self.tree.children(i).next(),
            (d, _) => (n.par != crate::tree::NONE).then(|| { let k: Vec<_> = self.tree.children(n.par).collect(); let at = k.iter().position(|k| *k == i).unwrap() as i32; k.get((at + d) as usize).copied() }).flatten(),
        };
        if let Some(t) = to { self.go_to(t) }
    }

    /// Lights the whole path to the top, and everything below.
    pub fn pick(&mut self, i: Option<u32>) {
        if self.picked != i { self.steer.panel = None }
        let borrowed = self.steer.borrowed;
        self.mark_pick(i);
        if borrowed { self.fold(|_| {}, None) }
        if self.steer.moving && self.reproject() && i.is_none() {
            let cam = self.hand.to;
            if !self.tree.shown.iter().any(|&j| {
                let r = self.tree.nodes[j as usize].r;
                let p = cam.to_screen(Point::new(r.x + r.w / 2., r.y + r.h / 2.));
                (0. ..self.size.0).contains(&p.x) && (0. ..self.size.1).contains(&p.y)
            }) { self.fly(self.whole()); self.steer.all = true }
        }
    }

    pub(crate) fn mark_pick(&mut self, i: Option<u32>) {
        self.picked = i;
        self.steer.borrowed = false;
        // Whatever he picks now counts, and not a card that went away before it.
        self.lost = None;
        self.changed += 1;
        self.lit = i.filter(|i| *i != self.tree.root).map(|i| {
            let mut l = vec![false; self.tree.nodes.len()];
            for n in self.tree.path_up(i).into_iter().chain(self.tree.branch(i)) { l[n as usize] = true }
            l
        });
    }

    /// A click opens or folds a list, or lights a card's path. A second click opens the real thing.
    pub fn click(&mut self, p: Point) {
        self.steer.side = None;
        // A fresh read can change the label, the index and even what sits
        // under the pointer. Only the first press identifies the intended card.
        if let Some(first) = self.steer.clicked.take().filter(|s| s.repeats(self.now, p)) {
            let Some(i) = first.key.and_then(|k| self.tree.find(k)) else { return };
            let n = &self.tree.nodes[i as usize];
            if n.hidden { return }
            if n.what == What::Pc { return self.everything() }
            let a = self.acts(i)[0];
            return self.act(a, i)
        }
        // A number can stand a little outside its card, and it's still that card's.
        let knob = self.knob_at(p);
        let i = knob.or_else(|| self.under(p));
        if let Some(i) = i {
            let n = &self.tree.nodes[i as usize];
            if self.tree.overview && knob.is_none() && matches!(n.kind,Kind::Area|Kind::Project) {
                return self.visit(i)
            }
            let fold = knob.is_some() || n.kind == Kind::More;
            self.steer.clicked = Some(Press { at: self.now, key: (!fold).then_some(n.key), point: p });
            if fold { return self.toggle(i) }
        }
        // With nothing picked, a click on nothing still says he's done with a card that's waiting to come back.
        if i != self.picked { self.leave(); self.pick(i) } else if i.is_none() { self.lost = None }
    }
}

pub fn home(t: &Tree, i: u32) -> String {
    let up: Vec<u32> = t.path_up(i).into_iter().skip(1).filter(|p| !matches!(t.nodes[*p as usize].what, What::Pc | What::List)).collect();
    let name = |p: &u32| t.nodes[*p as usize].title();
    let near = up.first().map(name).unwrap_or("");
    match up.iter().find(|p| t.nodes[**p as usize].kind == Kind::Project) { Some(p) if name(p) != near => format!("{near}, {}", name(p)), _ => near.into() }
}
