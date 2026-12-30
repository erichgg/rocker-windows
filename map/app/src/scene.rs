//! What a frame draws: a port of the drawing's `shape()`, `card()`, `bez()`, `line()`, and `knob()`.
//! Sizes are the map's own units, turned into pixels at the end.

use crate::gpu::{Boxy, Curve, Scene};
use crate::look::*;
use crate::text::{self, Cut, Line, Words};
use crate::thumbs::{Ask, LARGE, LOGO, Thumbs};
use crate::tree::{Fan, Kind, Node, State, Tree, What};
use crate::{Camera, Level, Point, Rect, level};

fn mix(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }
/// To a whole pixel, the same way on both sides of zero.
fn whole_px(v: f32) -> f32 { (v + 0.5).floor() }
fn sixty_fourth(v: f32) -> f32 { (v * 64.).round() / 64. }
fn ease(t: f32) -> f32 { let t = t.clamp(0., 1.); t * t * (3. - 2. * t) }
const WIDE: [f32; 6] = [1.8, 1.6, 1.5, 1.4, 1.3, 1.2];

/// Each card's words, shaped once, and its colours.
pub struct Card { pub projects: Option<usize>, facts: Option<Box<Facts>>, name: Line, say: Line, when: Line, count: Line, chats: Line, letter: Line, hue: Hue }
struct Facts {
    state: Line,
    summary: Line,
    owner: Option<Line>,
    status_items: Vec<(u32, Line)>,
    file: Line,
    preview: Option<u64>,
    hours: Line,
    rows: Vec<(u64,Line,Line)>,
    total: Line,
    time: Line,
    helpers: Line,
    helper_count: Line,
    photo_count: Line,
    kind: Line,
    code: bool,
    excerpt: std::cell::RefCell<Option<crate::excerpt::Excerpt>>,
    dimensions: std::cell::OnceCell<Line>,
}

fn times(n:&Node)->String {
    if n.since <= 0 { return String::new() }
    let from=crate::load::clock(n.since);
    if matches!(n.state,State::Working|State::Waiting) { format!("{from} to now") }
    else if n.time>n.since { format!("{from} to {}",crate::load::clock(n.time)) }
    else { String::new() }
}

pub(crate) fn project_count(total: usize) -> String {
    format!("{total} {}", if total == 1 { "project" } else { "projects" })
}

impl Card {
    pub fn recolour(&mut self, h: f32, light: bool) { self.hue = Hue::themed(h, light) }
    pub fn new(t: &Tree, i: u32, w: &mut Words, ageless: bool, light: bool) -> Card {
        let n = &t.nodes[i as usize];
        let weight = match n.kind { Kind::Chat => 3, Kind::File | Kind::More => 2, Kind::Mini => 1, _ => 4 };
        let count = if let Some(count) = t.project_counts.get(&i) {
            if n.kind==Kind::Pc { project_count(*count) } else { count.to_string() }
        } else if n.kind==Kind::Pc {
            project_count(t.nodes.iter().enumerate().filter(|&(k,v)|v.full==Kind::Project && t.summaries.get(k).is_some_and(Option::is_some)).count())
        } else if n.full==Kind::Area { t.children(i).filter(|&k|t.nodes[k as usize].full==Kind::Project).count().to_string() } else if n.what == What::List { n.kids.len().to_string() } else { if n.kind == Kind::Mini { if n.inside > 0 { format!("+{}", n.inside) } else { String::new() } } else { "+".into() } };
        let chats = match n.kind { Kind::Project => format!("{} {}", n.chats, if n.chats == 1 { "chat" } else { "chats" }), Kind::More => short(&n.name, n.kids.len()), _ => String::new() };
        let say = match n.full {
            Kind::File if n.say.is_empty() && !ageless => n.when.clone(),
            Kind::File if !n.when.is_empty() && !ageless => format!("{}, {}", n.say, n.when),
            _ => n.say.clone(),
        };
        let first: String = n.title().chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string()).unwrap_or_default();
        let unnamed = format!("Picture from {}", crate::load::clock(n.time));
        // A picture is plainly a picture: its name doesn't need the ending, and a tool's note in brackets is for its own page.
        let name = match n.what { What::Picture if machine(&n.name) => &unnamed, What::Picture => n.name.rsplit_once('.').map_or(n.name.as_str(), |s| s.0), What::Tool => n.name.split(" (").next().unwrap_or(""), _ => n.title() };
        if !crate::depth::allowed(t, i) {
            let private = if n.full == Kind::Project { "Private project" } else if n.full == Kind::Chat { "Private chat" } else { "Private" };
            return Card { projects: None, facts: None, name: w.line(private, weight), say: w.line("", 0), when: w.line("", 0), count: w.line("", 0), chats: w.line("", 0), letter: w.line("", 0), hue: Hue::themed(n.hue, light) };
        }
        let facts = t.summaries.get(i as usize).and_then(Option::as_deref).map(|s| {
            let file = s.first().map(|j| &t.nodes[j as usize]);
            Box::new(Facts {
                owner: n.link.as_ref().filter(|l| !l.caption.is_empty()).map(|l| w.line(&l.caption, 0)),
                state: w.line(crate::depth::status(n.state, n.stopped), 2),
                summary: w.line(&s.label(n.full == Kind::Project), 0),
                status_items: if n.full == Kind::Project {
                    s.status_parts().into_iter().map(|(c, text)| (c, w.line(&text, 0))).collect()
                } else { vec![] },
                file: w.line(file.map_or("", |v| v.name.as_str()), 3),
                preview: file.map(|v| v.key),
                hours: w.line(if n.full==Kind::Project { "Chats by hour · today" } else { "" }, 0),
                total: w.line(&format!("{} chat{}  ·  {} helper{}",s.leads,if s.leads==1 {""} else {"s"},s.helpers-s.leads,if s.helpers-s.leads==1 {""} else {"s"}),0),
                time: w.line(&times(n),0),
                helpers: w.line("Helpers", 0),
                helper_count: w.line(&s.helpers.to_string(), 0),
                photo_count: w.line(&format!("{} pictures", s.pictures), 0),
                kind: w.line(file.map_or("", |node| crate::excerpt::kind(&node.name)), 0),
                code: file.is_some_and(|node| crate::excerpt::kind(&node.name) != "Report"),
                excerpt: Default::default(),
                dimensions:Default::default(),
                rows: if n.full==Kind::Chat {s.lines().map(|j| {
                    let node=&t.nodes[j as usize];
                    let when=if node.full==Kind::Chat { times(node) } else { "Library".to_owned() };
                    (node.key,w.line(&node.name,0),w.line(&when,0))
                }).collect()} else {vec![]},
            })
        });
        Card { projects: t.project_counts.get(&i).copied(), facts, name: w.line(name, weight), say: w.line(&say, 0), when: w.line(&n.when, 0), count: w.line(&count, 4), chats: w.line(&chats, if n.kind == Kind::More { 4 } else { 0 }), letter: w.line(&first, 4), hue: Hue::themed(n.hue, light) }
    }
}

/// A name a program made up, such as exec-f0ef2df3-8276-4838-a6b1-0c9d. It tells him nothing.
fn machine(name: &str) -> bool {
    name.split(['-', '_', '.']).filter(|p| p.len() >= 4 && p.bytes().all(|b| b.is_ascii_hexdigit()) && p.bytes().any(|b| b.is_ascii_digit())).count() >= 3
}

/// A list's name from far away: the number, and one word for what it holds.
fn short(name: &str, n: usize) -> String {
    let name = name.split(", ").next().unwrap_or(name);
    // "1 file, 10 gone" is one file, not eleven.
    let n = name.split(' ').next().and_then(|n| n.replace(',', "").parse().ok()).unwrap_or(n);
    let word = match name.rsplit(' ').next().unwrap_or("") { "pictures" | "picture" => "pics", "scripts" | "script" => "scripts", "chats" | "chat" => "older", "finished" => "done", "stopped" => "ended", "pages" | "page" if n == 1 => "page", "projects" | "project" => "quiet", "checks" | "check" => "checks", "home" => "loose", w => w };
    if n == 1 { format!("1 {}", word.strip_suffix('s').unwrap_or(word)) } else { format!("{n} {word}") }
}

pub struct Look<'a> {
    pub tree: &'a Tree,
    /// Made a few at a time, just before they're first seen. One that isn't ready is a plain box for a frame.
    pub cards: &'a [Option<Box<Card>>],
    pub words: &'a mut Words,
    pub hours: &'a crate::depth::Hours,
    pub thumbs: &'a mut Thumbs,
    pub scene: &'a mut Scene,
    pub cam: Camera,
    pub size: (f32, f32),
    pub scale: f32,
    /// Off a zoom glide, everything sits on whole pixels.
    pub still: bool,
    /// How far past the screen's edges to build, in pixels, so a drag can slide what's there.
    pub past: f32,
    /// How much of the detail shows: 1 near, 0 far, in between for a moment when it changes.
    pub detail: f32,
    /// The same for file names, and for everything a card says up close.
    pub names: f32,
    pub close: f32,
    pub lit: Option<&'a [bool]>,
    pub picked: Option<u32>,
    pub frame: u32,
    pub drawn: u32,
    /// How long ago things were is left out, but keeps its room.
    pub ageless: bool,
    pub light: bool,
}

/// On whole pixels: a still picture is sharp, and a drag never makes the letters shimmer.
pub fn snapped(c: Camera) -> Camera {
    let z = c.zoom();
    Camera::unsnapped(Point::new((c.origin.x * z).round() / z, (c.origin.y * z).round() / z), z)
}

/// The line into a card: x, where it leaves the parent, where the curve starts, then x and y at the end.
pub fn wire(p: &Node, c: &Node) -> [f32; 5] {
    let hang = p.fan == Fan::Hang;
    let (a, x) = if hang { (p.r.x + 21., c.r.x + (c.r.w / 2.).min(62.)) } else { (p.r.x + p.r.w / 2., c.r.x + c.r.w / 2.) };
    let (from, y) = (p.r.y + p.r.h, c.r.y);
    let y0 = from.min(y).max(y - if c.gap > 0. { c.gap } else { 60. });
    [a, from.min(y0), y0, x, y]
}

/// Where a card's box starts and how wide it is, when its name needs this much room.
fn grown(t: &Tree, i: u32, z: f32, scale: f32, need: impl FnOnce(&Node) -> f32) -> (f32, f32) {
    let o = &t.nodes[i as usize];
    let (x, w) = (o.r.x, o.r.w);
    if !matches!(o.kind, Kind::Pc | Kind::Area | Kind::Project | Kind::Folder) { return (x, w) }
    let far = 1. - ease((z / scale - 0.5) / 0.14);
    if far <= 0. { return (x, w) }
    let hang = o.par != crate::tree::NONE && t.nodes[o.par as usize].fan == Fan::Hang;
    let room = if o.kind == Kind::Pc { 9e9 } else if hang { w + 91. } else { w.max(o.bw + if o.par == crate::tree::NONE { 0. } else { crate::tree::gap(t.nodes[o.par as usize].kind) - 8. }) };
    let w2 = mix(w, w.max(need(o).min(room)), far);
    (if !hang && o.fan != Fan::Hang { x - (w2 - w) / 2. } else { x }, w2)
}

/// The most room a card's box can take, before its name is measured.
pub fn reach(t: &Tree, i: u32, z: f32, scale: f32) -> Rect {
    let r = t.nodes[i as usize].r;
    let (x, w) = grown(t, i, z, scale, |_| f32::INFINITY);
    Rect::new(x, r.y, w, r.h)
}

impl Look<'_> {
    fn x(&self, x: f32) -> f32 { self.at(x, self.cam.origin.x) }
    fn y(&self, y: f32) -> f32 { self.at(y, self.cam.origin.y) }
    /// Whether any of it is on the screen, and not only drawn past the edge.
    fn in_view(&self, r: Rect) -> bool { let z = self.cam.zoom(); r.intersects(&Rect::new(self.cam.origin.x, self.cam.origin.y, self.size.0 / z, self.size.1 / z)) }
    /// Standing still, a place is settled to a 64th of a pixel before the camera is taken off, so it falls the same way
    /// wherever the camera is, and nothing jumps by a pixel in a drag.
    fn at(&self, v: f32, o: f32) -> f32 {
        let z = self.cam.zoom();
        if self.still { ((v as f64 * z as f64 * 64.).round() / 64. - (o * z).round() as f64) as f32 } else { (v - o) * z }
    }
    fn solid(&self, v: u32) -> Ink { Ink::new(rgb(colour(self.light, v))) }
    fn ink(&self, s: State) -> Ink { self.solid(match s { State::Waiting => WAIT, State::Failed => FAIL, State::Missed => FAINT, State::Asked => ASKED, _ => WORK }) }

    fn block(&mut self, r: Rect, corner: f32, fill: u32, line: u32, width: f32, dash: bool) {
        let z = self.cam.zoom();
        let (mut x, mut y, mut x2, mut y2) = (self.x(r.x), self.y(r.y), self.x(r.right()), self.y(r.bottom()));
        if self.still { (x, y, x2, y2) = (whole_px(x), whole_px(y), whole_px(x2), whole_px(y2)) }
        let (w, h) = (x2 - x, y2 - y);
        let corner = (corner * z).min(w / 2.).min(h / 2.);
        self.scene.boxes.push(Boxy { at: [x, y, w, h], from: [0.; 4], fill, line, shape: [corner, width * z, 0., 13. * z], kind: if dash { 3 } else { 0 } });
    }

    fn dot(&mut self, x: f32, y: f32, r: f32, c: u32) {
        let z = self.cam.zoom();
        let (px, py, r) = (self.x(x), self.y(y), r * z);
        self.scene.boxes.push(Boxy { at: [px - r, py - r, r * 2., r * 2.], from: [0.; 4], fill: c, line: 0, shape: [r, 0., 0., 1.], kind: 0 });
    }

    /// Words with their middle at `y`. `align` is 0 for left, 0.5 for the middle, 1 for right.
    fn say(&mut self, l: &Line, c: Cut, x: f32, y: f32, size: f32, ink: u32, align: f32) {
        let z = self.cam.zoom();
        let mut px = size * z;
        if ink >> 24 == 0 || c.to <= c.from && !c.dots { return }
        // Templum's levels: letters while they can be read, then a bar, then nothing.
        match level(size, z) {
            Level::Full => {}
            Level::Silhouette => return self.block(Rect::new(x - c.width * size * align, y - size * 0.2, c.width * size, size * 0.4), size, Ink(ink).fade(0.5), 0, 0., false),
            _ => return,
        }
        if self.still { px = text::settle(px) }
        let sx = self.x(x) - sixty_fourth(c.width * px * align);
        let sy = self.y(y) + sixty_fourth(px * 0.35);
        let m = self.past;
        if sy < -px - m || sy > self.size.1 + px + m || sx > self.size.0 + m || sx + c.width * px < -m { return }
        let w = l.weight as usize;
        let still = self.still;
        let (dots, dots_w) = (self.words.dots[w].at[0].0, self.words.dots[w].width);
        let Some(p) = self.words.page(w, px) else { return };
        let k = px / p.px;
        let exact = still && (k - 1.).abs() < 1e-3;
        let out = &mut self.scene.boxes;
        let mut put = |g: u16, gx: f32| {
            let pen = sx + if exact { sixty_fourth(gx * px) } else { gx * px };
            let (at, s) = if exact {
                let part = ((pen - pen.floor()) * p.quarters as f32).floor();
                let s = p.slots[g as usize * p.quarters + part as usize];
                ([pen.floor() + s.left as f32, whole_px(sy) - s.top as f32, s.w as f32, s.h as f32], s)
            } else {
                // One more pixel all round, so a stretched letter keeps its soft edge.
                let s = p.slots[g as usize * p.quarters];
                ([pen + (s.left as f32 - 1.) * k, sy - (s.top as f32 + 1.) * k, (s.w as f32 + 2.) * k, (s.h as f32 + 2.) * k], s)
            };
            if s.w == 0 { return }
            let e = if exact { 0. } else { 1. };
            out.push(Boxy { at, from: [s.u as f32 - e, s.v as f32 - e, s.w as f32 + 2. * e, s.h as f32 + 2. * e], fill: ink, line: 0, shape: [0., 0., p.layer as f32, 0.], kind: 1 });
        };
        for g in &l.at[c.from as usize..c.to as usize] { put(g.0, g.1 - c.x) }
        if c.dots { put(dots, c.width - dots_w) }
    }

    fn whole(l: &Line) -> Cut { Cut { from: 0, to: l.at.len() as u16, x: 0., width: l.width, dots: false } }

    /// Far out, a project's box grows so its name can still be read.
    pub fn shape(&self, i: u32) -> (f32, f32) {
        let z = self.cam.zoom();
        grown(self.tree, i, z, self.scale, |o| {
            let Some(c) = &self.cards[i as usize] else { return 0. };
            let logo = o.kind == Kind::Project;
            (c.name.width * self.scale * if o.kind == Kind::Pc { 15. } else if logo { 12.8 } else { 11.6 } + if logo { 23. } else { 0. } + if o.hot != State::Quiet { 11. } else { 0. } + 16.) / z
        })
    }

    pub fn draw(&mut self) {
        let z = self.cam.zoom();
        if self.still { self.cam = snapped(self.cam) }
        self.scene.clear();
        let screen = Rect::new(self.cam.origin.x, self.cam.origin.y, self.size.0 / z, self.size.1 / z);
        let m = self.past / z;
        let seen = Rect::new(screen.x - m, screen.y - m, screen.w + 2. * m, screen.h + 2. * m);
        let t = self.tree;
        for &i in &t.shown {
            let o = &t.nodes[i as usize];
            if i == t.root || o.par == crate::tree::NONE { continue }
            if t.pair.is_some() && o.kind==Kind::Project { continue }
            if t.overview && (o.kind==Kind::Project || o.kind==Kind::Area && o.r.y>230.) { continue }
            let p = &t.nodes[o.par as usize];
            if o.tucked {
                // One panel behind all the small cards of an open list.
                if t.small(o.par).next() == Some(i) {
                    if let Some(r) = t.panel(o.par).filter(|r| r.intersects(&seen)) { let a = self.dim(o.par, 0.4); self.block(r, 16., self.solid(ROW).fade(a), 0, 0., false) }
                }
                continue;
            }
            let b = wire(p, o);
            let (l, r) = (b[0].min(b[3]) - 9., b[0].max(b[3]) + 9.);
            if r < seen.x || l > seen.right() || b[4] + 9. < seen.y || b[1] - 9. > seen.bottom() { continue }
            let on = self.lit.is_some_and(|l| l[i as usize] && l[o.par as usize]);
            let hot = !t.overview && (o.hot == State::Waiting || o.hot == State::Working);
            let w = (WIDE[p.depth.min(5)] .min(4.2 / z)).max(if hot { 1.5 } else { 1. } / z);
            let ink = if hot { self.ink(o.hot) } else if on { Hue::themed(o.hue, self.light).sub } else { Hue::themed(o.hue, self.light).wire };
            let mut a = [self.x(b[0]), self.y(b[1]), self.y(b[2])];
            let mut e = [self.x(b[3]), self.y(b[4]), w * z];
            if self.still { a = a.map(whole_px); e = [whole_px(e[0]), whole_px(e[1]), e[2]] }
            let long = (a[0] - e[0]).abs().max(e[1] - a[2]) > 160.;
            self.scene.curves[if on { 2 } else { hot as usize }][long as usize].push(Curve { a, b: e, ink: ink.fade(if hot { 0.88 } else { 0.72 }) });
        }
        if t.overview {
            // One clean trunk per group column, and one short branch into each project card.
            let line_w = (1.6f32).max(1.1 / z);
            for spine in &t.spines {
                let area = &t.nodes[spine.area as usize];
                let spine_ink = Hue::themed(area.hue, self.light).wire.fade(0.72);
                let mut a = [self.x(area.r.x + area.r.w / 2.), self.y(area.r.bottom()), self.y(area.r.bottom() + 6.)];
                let mut e = [self.x(spine.x), self.y(spine.top), line_w * z];
                if self.still { a = a.map(whole_px); e = [whole_px(e[0]), whole_px(e[1]), e[2]] }
                let long = (a[0] - e[0]).abs().max(e[1] - a[2]) > 160.;
                self.scene.curves[0][long as usize].push(Curve { a, b: e, ink: spine_ink });
                if spine.bottom > spine.top {
                    self.block(Rect::new(spine.x - line_w / 2., spine.top, line_w, spine.bottom - spine.top), line_w / 2., spine_ink, 0, 0., false);
                }
                for &p in &spine.items {
                    let o = &t.nodes[p as usize];
                    let cy = o.r.y + o.r.h / 2.;
                    let on = self.picked == Some(p) || self.lit.is_some_and(|l| l[p as usize]);
                    let twig = if on { Hue::themed(o.hue, self.light).sub.fade(0.95) } else { Hue::themed(o.hue, self.light).wire.fade(0.84) };
                    let tw = if on { line_w * 1.4 } else { line_w };
                    self.block(Rect::new(spine.x, cy - tw / 2., (o.r.x - spine.x).max(0.), tw), tw / 2., twig, 0, 0., false);
                    self.dot(spine.x, cy, tw * 0.75, twig);
                }
            }
        }
        let wide = Rect::new(seen.x - 150., seen.y - 30., seen.w + 300., seen.h + 40.);
        self.drawn = 0;
        for &i in &t.shown {
            let r = &t.nodes[i as usize].r;
            // A box can start well before its card, and has to be there when a drag brings it in.
            let (x, w) = self.shape(i);
            if !Rect::new(x, r.y, w, r.h).intersects(&wide) { continue }
            self.drawn += r.intersects(&screen) as u32;
            self.card(i, (x, w));
        }
    }

    fn dim(&self, i: u32, a: f32) -> f32 { (if self.tree.nodes[i as usize].gone { 0.5 } else { 1. }) * if self.tree.pair.is_none() && self.lit.is_some_and(|l| !l[i as usize]) { a } else { 1. } }

    // Reuse the file atlas. The same file on a project, a chat, and its own card makes one request.
    // Walk only the prepared indices from this frame's tree, never a path saved on an old card.
    fn preview(&mut self, i: u32, r: Rect, alpha: f32) { self.preview_box(i, r, alpha, false) }

    fn preview_box(&mut self, i: u32, r: Rect, alpha: f32, all_round: bool) {
        self.preview_content(i,r,alpha,all_round,None)
    }

    fn preview_content(&mut self, i: u32, r: Rect, alpha: f32, all_round: bool, chat: Option<(&Facts,Ink)>) {
        let z = self.cam.zoom();
        if alpha <= 0.01 || r.w * z < 32. { return }
        let n = &self.tree.nodes[i as usize];
        if !crate::depth::allowed(self.tree, i) || n.gone || n.path.is_none() { return }
        let key = n.key ^ ((self.light as u64) << 63) ^ (n.time as u64).rotate_left(20);
        let Some((large, place)) = self.thumbs.place(self.frame, Ask {
            light: self.light, key, near: r.w*z > 130., view: self.in_view(r), logo: false,
            path: n.path.clone(), name: n.name.clone(), hue: n.hue,
        }) else { return };
        if let Some((facts,accent)) = chat && let Some(text) = self.thumbs.pages.get(&key).cloned() {
            let mut cached = facts.excerpt.borrow_mut();
            if cached.as_ref().is_none_or(|e| e.width != r.w || !std::sync::Arc::ptr_eq(&text,&e.source)) {
                *cached = Some(crate::excerpt::prepare(self.words, text, r.w, facts.code));
            }
            return self.document(cached.as_ref().unwrap(),r,facts.code,accent)
        }
        let (mut x, mut y, mut w, mut h) = (self.x(r.x), self.y(r.y), r.w*z, r.h*z);
        if self.still { (x,y,w,h)=(whole_px(x),whole_px(y),whole_px(w),whole_px(h)) }
        self.scene.boxes.push(Boxy { at:[x,y,w,h], from:[0.,0.,1.,1.], fill:self.solid(FG).fade(alpha), line: if all_round { 0xff00_0000 } else { 0 },
            shape:[7.*z,0.,place as f32,(LARGE.0 as f32 / w).log2().clamp(0.,2.)], kind: if large { 4 } else { 2 } });
    }

    /// Draw status items with individual colored dots (`● 1 waiting   ● 2 working`),
    /// either left-to-right from `x` (`align == 0.`) or right-to-left ending at `x` (`align == 1.`).
    fn status_row(&mut self, items: &[(u32, Line)], x: f32, y: f32, size: f32, max_w: f32, text_ink: Ink, alpha: f32, align: f32) -> f32 {
        let dot_r = (size * 0.25).clamp(3., 4.);
        let dot_gap = dot_r * 2. + 6.;
        let item_gap = 14.;
        let total: f32 = items.iter().enumerate().map(|(k, (_, l))| {
            (if k > 0 { item_gap } else { 0. }) + dot_gap + l.width * size
        }).sum();
        let mut cx = if align > 0.5 { x - total.min(max_w) } else { x };
        let limit = if align > 0.5 { x } else { x + max_w };
        for (k, (code, line)) in items.iter().enumerate() {
            if k > 0 { cx += item_gap; }
            if cx + dot_gap + 14. > limit { break }
            let dot_ink = self.solid(*code);
            self.dot(cx + dot_r, y, dot_r, dot_ink.fade(alpha));
            cx += dot_gap;
            let room = (limit - cx).max(0.);
            let cut = line.fit(0, room / size, self.words_dots(0));
            self.say(line, cut, cx, y, size, text_ink.fade(alpha), 0.);
            cx += cut.width * size;
        }
        total.min(max_w)
    }

    fn document(&mut self, doc: &crate::excerpt::Excerpt, r: Rect, code: bool, accent: Ink) {
        use crate::excerpt::Tone;
        let pitch = if code { 18. } else { 21. };
        if !code {
            self.block(Rect::new(r.x+9., r.y+5., 2., doc.rows.len() as f32*pitch), 1., accent.fade(0.9), 0, 0., false);
        }
        for (i,row) in doc.rows.iter().enumerate() {
            let y=r.y+15.+i as f32*pitch;
            if let Some(number) = &row.number {
                self.say(number,Self::whole(number),r.x+21.,y,12.,self.solid(SOFT).fade(1.),1.);
            }
            let mut x = r.x + if code { 30. } else { 19. };
            for (line,tone) in &row.spans {
                let ink = match tone {
                    Tone::Body => FG,
                    Tone::Comment => SOFT,
                    Tone::Keyword => if self.light {0x8b3172} else {0xf2a7d8},
                    Tone::Number => if self.light {0x167047} else {0x93d6a8},
                    Tone::Code => if self.light {0x145fa0} else {0x91c9ff},
                };
                self.say(line,Self::whole(line),x,y,doc.size,self.solid(ink).fade(1.),0.);
                x+=line.width*doc.size;
            }
        }
    }

    fn angled(&mut self, r:Rect, angle:f32, ink:u32, outline:bool) {
        let z = self.cam.zoom();
        let (sin,cos) = angle.sin_cos();
        self.scene.boxes.push(Boxy {
            at:[self.x(r.x), self.y(r.y), r.w*z, r.h*z], from:[cos,sin,0.,0.],
            fill:if outline {0} else {ink}, line:if outline {ink} else {0},
            shape:[0.8*z,if outline {1.2*z} else {0.},0.,0.], kind:5,
        });
    }

    fn books(&mut self,x:f32,y:f32,ink:u32) {
        // Two upright spines and the leaning book from library-big.
        self.block(Rect::new(x-2.,y-7.,7.,14.),1.,0,ink,1.2,false);
        self.block(Rect::new(x+1.,y-7.,1.2,14.),0.,ink,0,0.,false);
        self.angled(Rect::new(x+6.5,y-7.,4.,14.),-0.34,ink,true);
    }

    fn picture_mark(&mut self,x:f32,y:f32,ink:u32) {
        self.block(Rect::new(x,y-6.5,13.,13.),2.,0,ink,1.2,false);
        self.dot(x+4.,y-2.5,1.3,ink);
        self.angled(Rect::new(x+1.,y+1.5,9.,1.35),-0.75,ink,false);
        self.angled(Rect::new(x+8.,y-0.4,4.5,1.35),0.7,ink,false);
    }

    fn file_mark(&mut self,x:f32,y:f32,ink:u32) {
        self.block(Rect::new(x,y-7.,11.,14.),2.,0,ink,1.25,false);
        for dy in [-2.,2.] {self.block(Rect::new(x+2.5,y+dy,6.,1.),0.5,ink,0,0.,false)}
    }

    fn clock(&mut self,x:f32,y:f32,ink:u32) {
        self.block(Rect::new(x-6.,y-6.,12.,12.),6.,0,ink,1.,false);
        self.block(Rect::new(x-0.6,y-4.,1.2,4.6),0.6,ink,0,0.,false);
        self.block(Rect::new(x,y-0.6,3.,1.2),0.6,ink,0,0.,false);
    }

    fn chat_card(&mut self,i:u32,c:&Card,f:&Facts,s:&crate::depth::Summary) {
        use crate::depth::{CHAT_HEAD,CHAT_TEXT};
        let n=&self.tree.nodes[i as usize];
        let Rect{x,y,w,h}=n.r;
        let fg=self.solid(FG);
        let soft=self.solid(SOFT);
        let accent=Ink::new(lch(if self.light {0.49} else {0.76},0.12,n.hue));
        let state=if n.state==State::Quiet {self.solid(if n.stopped {SOFT} else {0x00d492})} else {self.ink(n.state)};
        let border=if n.state==State::Waiting {state} else {accent};
        let pad=11.;
        let x1=x+pad;
        let end=x+w-pad;
        let room=w-2.*pad;
        self.block(n.r,14.,self.solid(PAPER).fade(1.),border.fade(0.65),1.4,false);
        self.block(Rect::new(x+1.,y+1.,w-2.,CHAT_HEAD-1.),13.,accent.fade(if self.light {0.11} else {0.074}),0,0.,false);
        let status_size=if w<255. {12.} else {14.};
        let width=f.state.width*status_size;
        let title_size=if w<255. {14.} else {16.5};
        let mut parts=[Cut::default();2];
        let count=c.name.wrap((room-width-19.)/title_size,self.words_dots(3),&mut parts).0;
        let top=if count>1 {13.} else {17.};
        let time=if count>1 {46.} else {40.};
        for (k,part) in parts[..count].iter().enumerate() {
            self.say(&c.name,*part,x1,y+top+k as f32*16.,title_size,fg.fade(1.),0.);
        }
        self.dot(end-width-7.,y+top,3.6,state.fade(1.));
        self.say(&f.state,Self::whole(&f.state),end,y+top,status_size,state.fade(1.),1.);
        if !self.ageless {
            if f.time.width>0. {
                self.clock(x1+6.,y+time,soft.fade(1.));
                self.say(&f.time,f.time.fit(0,(room-78.)/13.,self.words_dots(0)),x1+19.,y+time,13.,soft.fade(1.),0.);
            }
            self.say(&c.when,c.when.fit(0,66./13.,self.words_dots(0)),end,y+time,13.,soft.fade(1.),1.);
        }
        let mut yy=y+CHAT_HEAD;
        if let Some(file)=s.first() {
            let node=&self.tree.nodes[file as usize];
            if node.what==What::Picture {
                self.preview(file,Rect::new(x+1.,yy,w-2.,w*0.61),1.);
                yy+=w*0.61;
            }
            if node.what==What::Picture { self.picture_mark(x1,yy+15.,accent.fade(1.)); }
            else { self.file_mark(x1,yy+15.,accent.fade(1.)); }
            let mut right=end;
            if node.what==What::Picture {
                let key=node.key ^ ((self.light as u64)<<63) ^ (node.time as u64).rotate_left(20);
                if let Some(&(iw,ih))=self.thumbs.sizes.get(&key) {
                    let dimensions=f.dimensions.get_or_init(||self.words.line(&format!("{iw} × {ih}"),0));
                    self.say(dimensions,Self::whole(dimensions),end,yy+15.,12.,soft.fade(1.),1.);
                    right-=dimensions.width*12.+6.;
                }
            } else {
                let kind=f.kind.fit(0,room*0.27/13.,self.words_dots(0));
                self.say(&f.kind,kind,end,yy+15.,13.,soft.fade(1.),1.);
                right-=kind.width*13.+7.;
            }
            self.say(&f.file,f.file.fit(0,(right-x1-20.)/14.,self.words_dots(3)),x1+18.,yy+15.,14.,fg.fade(1.),0.);
            yy+=30.;
            if node.what!=What::Picture {
                self.preview_content(file,Rect::new(x+2.,yy,w-4.,CHAT_TEXT),1.,false,Some((f,accent)));
                yy+=CHAT_TEXT;
            } else if s.photos.len()>1 {
                let tw=crate::depth::thumbnail_width(w);
                let text=f.photo_count.fit(0,72./12.,self.words_dots(0));
                self.say(&f.photo_count,text,end,yy+21.,12.,soft.fade(1.),1.);
                for (k,&j) in s.photos.iter().enumerate() {
                    self.preview(j,Rect::new(x1+k as f32*(tw+5.),yy+3.,tw,38.),1.);
                }
                yy+=46.;
            }
        }
        if s.helpers>0 {
            self.say(&f.helpers,Self::whole(&f.helpers),x1,yy+13.,13.,soft.fade(1.),0.);
            self.say(&f.helper_count,Self::whole(&f.helper_count),end,yy+13.,13.,soft.fade(1.),1.);
            yy+=26.;
        }
        for (j,(key,title,meta)) in s.lines().zip(&f.rows) {
            let child=&self.tree.nodes[j as usize];
            let file=child.full==Kind::File;
            let mid=yy+14.;
            yy+=27.;
            if child.key!=*key || !crate::depth::allowed(self.tree,j) { continue }
            if file {
                if child.what==What::Picture { self.picture_mark(x1,mid,accent.fade(1.)); }
                else { self.file_mark(x1,mid,accent.fade(1.)); }
                self.books(end-13.,mid,soft.fade(1.));
            } else {
                let color=if child.state==State::Quiet {self.solid(0x00d492)} else {self.ink(child.state)};
                self.dot(x1+4.,mid,3.5,color.fade(1.));
                self.say(meta,meta.fit(0,(room*0.48)/12.,self.words_dots(0)),end,mid,12.,soft.fade(1.),1.);
            }
            let after=if file {20.} else {(meta.width*12.+7.).min(room*0.48+7.)};
            self.say(title,title.fit(0,(room-20.-after)/13.5,self.words_dots(0)),x1+18.,mid,13.5,fg.fade(1.),0.);
        }
        debug_assert!((y+h-yy-12.).abs()<1.);
        self.finish(i,1.);
    }

    fn card(&mut self, i: u32, (x, w): (f32, f32)) {
        let o = &self.tree.nodes[i as usize];
        let z = self.cam.zoom();
        let a = self.dim(i, 0.3);
        let Some(c) = &self.cards[i as usize] else { return self.block(o.r, 14., self.solid(PAPER).fade(a), edge(self.light).fade(a), 1.2f32.max(1. / z), false) };
        if self.tree.pair.is_some() && o.kind==Kind::Chat && z>0.36
            && let (Some(f),Some(s))=(c.facts.as_deref(),self.tree.summaries[i as usize].as_deref()) {
            return self.chat_card(i,c,f,s)
        }
        let (y, h) = (o.r.y, o.r.h);
        let d = if (o.kind==Kind::Project && self.tree.overview || self.tree.pair.is_some()) && z>0.26 { 1. } else { ease(self.close) };
        let light = self.light;
        let plain = |v| Ink::new(rgb(colour(light, v)));
        let (fg, soft) = (plain(FG), plain(SOFT));
        let busy = o.state != State::Quiet;
        let status = self.ink(o.state);
        let round = match o.kind { Kind::Chat => 20., Kind::Mini => 9., _ => 14. };
        let hollow = o.kind == Kind::More && self.names < 0.5 && !o.open;
        let mut width = 1.2f32.max(1. / z);
        let (fill, edge) = match o.kind {
            Kind::Pc => (fg, fg),
            Kind::Area => (c.hue.area, c.hue.edge),
            Kind::Project => (c.hue.card, c.hue.edge),
            Kind::Folder => (plain(BG), c.hue.edge),
            Kind::Chat => { if busy { width = 1.6f32.max(2. / z) } (plain(PAPER), if busy { status } else { c.hue.edge }) }
            Kind::More => (plain(ROW), edge(self.light)),
            _ => (plain(PAPER), edge(self.light)),
        };
        if !hollow {
            let edge = if o.kind == Kind::Mini && z < 0.3 { fill } else { edge };
            self.block(Rect::new(x, y, w, h), round, fill.fade(a), edge.fade(a), width, o.kind == Kind::Folder);
        }
        let cy = y + h / 2.;
        let dot_r = 5f32.max(3.6 / z);
        let dot_w = dot_r * 2. + 6f32.max(4. / z);
        match o.kind {
            Kind::Pc | Kind::Area | Kind::Project | Kind::Folder => {
                if self.tree.overview && o.kind==Kind::Pc && z>0.26 {
                    let ink=plain(BG).fade(1.);
                    self.block(Rect::new(x+18.,y+16.,20.,14.),3.,0,ink,1.8,false);
                    self.block(Rect::new(x+23.,y+33.,10.,2.),1.,ink,0,0.,false);
                    self.say(&c.name,c.name.fit(0,(w-168.)/21.,self.words_dots(4)),x+46.,y+26.,21.,ink,0.);
                    self.say(&c.count,Self::whole(&c.count),x+w-16.,y+26.,14.,ink,1.);
                    self.say(&c.say,c.say.fit(0,(w-36.)/15.,self.words_dots(0)),x+18.,y+58.,15.,ink,0.);
                    return
                }
                if self.tree.overview && o.kind==Kind::Area && o.r.y<230. {
                    let size=17f32.max(11.5/z).min(26.);
                    let cut=c.name.fit(0,(w-82.)/size,self.words_dots(4));
                    let start=x+42.;
                    let ink=c.hue.sub.fade(a);
                    match self.tree.nodes[self.tree.root as usize].kids.iter().position(|&k|k==i).unwrap_or(0)%3 {
                        0=>for j in 0..4 {
                            self.block(Rect::new(x+14.+(j%2) as f32*10.,cy-9.+(j/2) as f32*10.,7.5,7.5),2.,0,ink,1.6,false);
                        }
                        1=>{
                            self.block(Rect::new(x+14.,cy-9.,18.,18.),9.,0,ink,1.5,false);
                            for (dx,dy) in [(5.,-1.),(9.5,-4.5),(13.5,0.)] {self.dot(x+14.+dx,cy+dy,1.6,ink)}
                        }
                        _=>{
                            self.block(Rect::new(x+13.,cy-8.,20.,13.),2.8,0,ink,1.6,false);
                            self.block(Rect::new(x+18.,cy+7.,10.,1.8),0.9,ink,0,0.,false);
                        }
                    }
                    self.say(&c.name,cut,start,cy,size,c.hue.ink.fade(a),0.);
                    self.say(&c.count,Self::whole(&c.count),x+w-16.,cy,14.,c.hue.sub.fade(a),1.);
                    return
                }
                if self.tree.overview && o.kind==Kind::Project && d > 0.5 {
                    let pad = 14.;
                    let s = self.tree.summaries[i as usize].as_deref();
                    let pics = s.map_or(0, |s| s.photos.len());
                    let gallery = pics > 0 && w > 420.;
                    let text_end = if gallery { x + 286. } else { x + w - pad };
                    let logo_s = 38.;
                    let ly = y + pad;
                    let own = o.artwork().filter(|_| crate::depth::allowed(self.tree, i)).and_then(|l| self.thumbs.place(self.frame, Ask { light: self.light, key: o.key ^ ((self.light as u64) << 63) ^ 0x1060, near: logo_s * z > 36., view: self.in_view(Rect::new(x, y, w, h)), logo: true, path: Some(l.clone()), name: String::new(), hue: o.hue }));
                    if let Some((large, p)) = own {
                        let (x1, y1, side) = (self.x(x + pad), self.y(ly), logo_s * z);
                        let (x1, y1, side) = if self.still { (whole_px(x1), whole_px(y1), whole_px(side)) } else { (x1, y1, side) };
                        self.scene.boxes.push(Boxy { at: [x1, y1, side, side], from: [0., 0., LOGO, 1.], fill: fg.fade(a), line: 0xff00_0000, shape: [side * 0.22, 0., p as f32, (LARGE.1 as f32 / side).log2().clamp(0., 2.)], kind: if large { 4 } else { 2 } });
                    } else {
                        self.block(Rect::new(x + pad, ly, logo_s, logo_s), logo_s * 0.22, c.hue.logo.fade(a), 0, 0., false);
                        self.say(&c.letter, Self::whole(&c.letter), x + pad + logo_s / 2., ly + logo_s / 2., logo_s * 0.54, fg.fade(a), 0.5);
                    }
                    let tx = x + pad + logo_s + 11.;
                    let when_w = if !self.ageless && c.when.width > 0. {
                        self.say(&c.when, Self::whole(&c.when), text_end, y + 25., 12.5, c.hue.sub.fade(a), 1.);
                        c.when.width * 12.5 + 8.
                    } else { 0. };
                    let name_size = 18.5f32.max(11.5 * self.scale / z).min(24.);
                    let name_room = (text_end - tx - when_w).max(20.);
                    self.say(&c.name, c.name.fit(0, name_room / name_size, self.words_dots(4)), tx, y + 25., name_size, c.hue.ink.fade(a), 0.);
                    let chats = c.facts.as_deref().map_or(&c.chats, |f| &f.total);
                    let extra = if let Some(owner) = c.facts.as_ref().and_then(|f| f.owner.as_ref()) {
                        self.say(owner, owner.fit(0, (text_end - tx) / 15., self.words_dots(0)), tx, y + 46., 15., c.hue.ink.fade(a), 0.);
                        19.
                    } else { 0. };
                    self.say(chats, chats.fit(0, (text_end - tx).max(20.) / 13.5, self.words_dots(0)), tx, y + 46. + extra, 13.5, c.hue.sub.fade(a), 0.);
                    if let Some(f) = c.facts.as_deref() {
                        let status_y = y + extra + if h >= 200. { 84. } else { 76. };
                        if !f.status_items.is_empty() {
                            self.status_row(&f.status_items, x + pad, status_y, 14., text_end - x - pad, c.hue.ink, a, 0.);
                        } else if f.summary.width > 0. {
                            self.say(&f.summary, f.summary.fit(0, (text_end - x - pad) / 14., self.words_dots(0)), x + pad, status_y, 14., c.hue.ink.fade(a), 0.);
                        }
                        if let Some(hours) = self.hours.get(&o.key).filter(|hr| hr.iter().any(|&v| v > 0)) {
                            let peak = hours.iter().copied().max().unwrap_or(1).max(1);
                            let base = y + h - 14.;
                            let max_bar = if h >= 200. { 36. } else { 24. };
                            let tint = Ink::new(lch(if light { 0.45 } else { 0.78 }, 0.125, o.hue));
                            let end_h = if hours[24] > 0 { 25 } else { 24 };
                            let chart_w = (text_end - x - pad).max(60.);
                            let step = chart_w / end_h as f32;
                            for (j, &total) in hours[..end_h].iter().enumerate() {
                                self.block(Rect::new(x + pad + j as f32 * step, base - 1., (step - 2.).max(1.), 1.5), 0., tint.fade(0.32 * a), 0, 0., false);
                                if total == 0 { continue }
                                let bar = (max_bar * total as f32 / peak as f32).max(3.);
                                self.block(Rect::new(x + pad + j as f32 * step, base - bar, (step - 2.).max(1.), bar), 1., tint.fade(a), 0, 0., false);
                            }
                            self.say(&f.hours, Self::whole(&f.hours), x + pad, base - max_bar - 10., 12., c.hue.sub.fade(a), 0.);
                        }
                    }
                    if gallery && let Some(s) = s {
                        let gx = x + 300.;
                        let pw = x + w - pad - gx;
                        let stack = s.photos.len() > 1;
                        let hero_h = if stack { 126. } else { h - 2. * pad };
                        self.preview_box(s.photos[0], Rect::new(gx, y + pad, pw, hero_h), a, true);
                        for (k, &picture) in s.photos.iter().skip(1).enumerate() {
                            let sw = (pw - 8.) / 2.;
                            self.preview_box(picture, Rect::new(gx + k as f32 * (sw + 8.), y + pad + hero_h + 6., sw, 54.), a, true);
                        }
                    }
                    return self.finish(i, a)
                }
                let logo = o.kind == Kind::Project;
                let header=logo && self.tree.pair.is_some();
                let (ink, sub) = match o.kind { Kind::Pc => (plain(BG), plain(BG)), Kind::Folder => (fg, soft), _ => (c.hue.ink, c.hue.sub) };
                let (base, least) = match o.kind { Kind::Pc => (27f32, 15.), Kind::Area => (22., 11.6), Kind::Project => (20., 12.8), _ => (20., 11.6) };
                let size = (h * 0.86).min(base.max(least * self.scale / z));
                let pad = if o.kind == Kind::Area || o.kind == Kind::Pc { 18f32 } else { 14. }.max(5. / z);
                let mut at = x + pad;
                let ny = mix(cy, y + if logo { 28. } else { h * 0.36 }, d);
                // Keep the name ahead of the monogram in narrow overview cards.
                let available = w - 2. * pad - if o.hot != State::Quiet { dot_w } else { 0. };
                let icon = (available - c.name.width * (11. * self.scale / z) - 4. / z).min(19. / z);
                if logo && (d > 0. || icon * z >= 12. || self.scale <= 1.) {
                    let s = if header {34.} else {mix((h * 0.84).min(if self.scale > 1. { icon.max(12. / z) } else { 19. / z }), 54., d)};
                    let ly = if header {cy-s/2.} else {mix(cy - s / 2., y + 15., d)};
                    let own = o.artwork().filter(|_| crate::depth::allowed(self.tree, i)).and_then(|l| self.thumbs.place(self.frame, Ask { light: self.light, key: o.key ^ ((self.light as u64) << 63) ^ 0x1060, near: s * z > 40., view: self.in_view(Rect::new(x, y, w, h)), logo: true, path: Some(l.clone()), name: String::new(), hue: o.hue }));
                    if let Some((large, p)) = own {
                        let (x1, y1, side) = (self.x(at), self.y(ly), s * z);
                        let (x1, y1, side) = if self.still { (whole_px(x1), whole_px(y1), whole_px(side)) } else { (x1, y1, side) };
                        self.scene.boxes.push(Boxy { at: [x1, y1, side, side], from: [0., 0., LOGO, 1.], fill: fg.fade(a), line: 0xff00_0000, shape: [side * 0.22, 0., p as f32, (LARGE.1 as f32 / side).log2().clamp(0., 2.)], kind: if large { 4 } else { 2 } });
                    } else {
                        self.block(Rect::new(at, ly, s, s), s * 0.22, c.hue.logo.fade(a), 0, 0., false);
                        if s*z>=18. {
                            self.block(Rect::new(at+s*0.22,ly+s*0.26,s*0.25,s*0.16),s*0.04,fg.fade(a),0,0.,false);
                            self.block(Rect::new(at+s*0.22,ly+s*0.36,s*0.56,s*0.38),s*0.05,c.hue.logo.fade(a),fg.fade(a),s*0.046,false);
                        } else {
                            self.say(&c.letter, Self::whole(&c.letter), at+s/2.,ly+s/2.,s*0.6,fg.fade(a),0.5);
                        }
                    }
                    at += s + 12f32.max(4. / z);
                }
                if header && let Some(f)=&c.facts {
                    let end=x+w-pad;
                    let tail = if !f.status_items.is_empty() {
                        self.status_row(&f.status_items, end, cy, 13.5, w * 0.56, sub, a, 1.) + 14.
                    } else {
                        let tw = (f.summary.width*14.+16.).min(w*0.56);
                        self.say(&f.summary,f.summary.fit(0,tw/14.,self.words_dots(0)),end,cy,14.,sub.fade(a),1.);
                        tw
                    };
                    let room = (end-at-tail).max(12.);
                    if let Some(owner) = &f.owner {
                        self.say(owner,owner.fit(0,room/13.,self.words_dots(0)),at,cy+10.,13.,sub.fade(a),0.);
                    }
                    let top = if f.owner.is_some() { cy-9. } else { cy };
                    self.say(&c.name,c.name.fit(0,room/18.,self.words_dots(4)),at,top,18.,ink.fade(a),0.);
                    return self.finish(i,a)
                }
                if o.hot != State::Quiet && logo {
                    let s = self.ink(o.hot);
                    self.dot(at + dot_r, ny, dot_r, s.fade(a));
                    at += dot_w;
                }
                let gallery = logo && self.tree.overview && self.tree.summaries[i as usize].as_deref().is_some_and(|s| !s.photos.is_empty()) && w>500.;
                let end = x + if gallery { w*0.52 } else { w } - pad;
                let when = if d > 0.02 && logo { c.when.width * 13.5 + 12. } else { 0. };
                if when > 0. && !self.ageless { self.say(&c.when, Self::whole(&c.when), end, ny, 13.5, sub.fade(a * d), 1.) }
                let room = end - at - when * d + 2.;
                let size = size.min(room / c.name.width * 0.995).max(size.min(11. * self.scale / z));
                let cut = c.name.fit(0, room / size, self.words_dots(4));
                let mid = if logo || o.kind == Kind::Folder { 0. } else { ((room - cut.width * size) / 2.).max(0.) * (1. - d) };
                let owner = c.facts.as_ref().and_then(|f| f.owner.as_ref()).filter(|_| logo && h*z >= 26.);
                let offset = if owner.is_some() { (6. / z).min(h*0.21)*(1.-d) } else { 0. };
                self.say(&c.name, cut, at + mid, ny-offset, size, ink.fade(a), 0.);
                if let Some(line) = owner {
                    let small = (10.5/z).max(15.).min(h*0.37);
                    self.say(line, line.fit(0,(end-at)/small,self.words_dots(0)),at,ny+offset+23.*d,small,sub.fade(a),0.);
                }
                if d > 0.02 && !logo { self.say(&c.say, c.say.fit(0, (end - x - pad) / 14.5, self.words_dots(0)), x + pad, y + h * 0.7, 14.5, sub.fade(a * d), 0.) }
                if d > 0.02 && logo {
                    let b = x + pad + 66.;
                    let room = end - b;
                    let chats=c.facts.as_deref().map_or(&c.chats,|f| &f.total);
                    self.say(chats, chats.fit(0, room / 15., self.words_dots(0)), b, y + if owner.is_some() { 74. } else { 56. }, 15., sub.fade(a*d), 0.);
                    if self.tree.pair.is_some() {return self.finish(i,a)}
                    if let Some(s) = self.tree.summaries[i as usize].as_deref() {
                        let current = c.facts.as_ref().map(|f| &f.summary).filter(|l| l.width > 0.).unwrap_or(&c.say);
                        let state=if s.failed>0 {plain(FAIL)} else if s.waiting>0 {plain(WAIT)} else if s.working>0 {plain(WORK)} else {plain(0x00d492)};
                        self.dot(x+pad+5., y+98.,4.,state.fade(a*d));
                        self.say(current, current.fit(0, (end-x-pad-17.) / 16., self.words_dots(0)), x+pad+16., y+98., 16., ink.fade(a*d), 0.);
                        if self.tree.overview && let (Some(hours), Some(f)) = (self.hours.get(&o.key), c.facts.as_deref()) {
                            let peak = hours.iter().copied().max().unwrap_or(1).max(1);
                            let base = y + h - 17.;
                            let tint=Ink::new(lch(if light {0.45} else {0.78},0.125,o.hue));
                            let end = if hours[24]>0 {25} else {24};
                            let step=(w*0.46-2.*pad)/end as f32;
                            for (j,&total) in hours[..end].iter().enumerate() {
                                self.block(Rect::new(x+pad+j as f32*step,base-1.,step-2.,1.5),0.,tint.fade(0.35*a*d),0,0.,false);
                                if total == 0 { continue }
                                let bar = (h*0.22).min(42.) * total as f32 / peak as f32;
                                self.block(Rect::new(x+pad+j as f32*step,base-bar,step-2.,bar),1.,tint.fade(a*d),0,0.,false);
                            }
                            self.say(&f.hours, Self::whole(&f.hours), x+pad,base-h*0.24-8.,13.,sub.fade(a*d),0.);
                        }
                        if gallery {
                            let gx=x+w*0.52;
                            let pw=w*0.48-pad;
                            let stack=s.photos.len()>1;
                            self.preview(s.photos[0], Rect::new(gx,y+pad,pw,if stack {116.} else {h-2.*pad}), a*d);
                            for (k,&picture) in s.photos.iter().skip(1).enumerate() {
                                let sw=(pw-8.)/2.;
                                self.preview(picture,Rect::new(gx+k as f32*(sw+8.),y+138.,sw,62.),a*d);
                            }
                        }
                    }
                }
            }
            Kind::Chat => {
                let near = self.detail;
                if near < 1. {
                    self.block(Rect::new(x, y, w, h), round, c.hue.card.fade(a * (1. - near)), if busy { status } else { c.hue.card }.fade(a * (1. - near)), width, false);
                    if busy { self.dot(x + w / 2., cy, (4.4 / z).min(26.), status.fade(a * (1. - near))) }
                }
                if near <= 0. { return self.finish(i, a) }
                let a2 = a * near;
                let s = self.tree.summaries.get(i as usize).and_then(Option::as_deref);
                let facts = c.facts.as_deref().filter(|_| s.is_some());
                let pad = 15.;
                let line = mix(cy, y+24., d);
                let size = mix((12. * self.scale / z).clamp(17., 39.), 18., d);
                let shown = if busy { self.dot(x+pad+dot_r, line, dot_r, status.fade(a2)); dot_w } else { 0. };
                let room = w - 2.*pad - shown;
                let mut lines = [Cut::default(); 2];
                let used = c.name.wrap(room / size, self.words_dots(3), &mut lines).0;
                for (k, cut) in lines[..used].iter().enumerate() {
                    let shift = (k as f32 - (used as f32 - 1.).max(0.) * 0.5 * (1.-d)) * size * 1.15;
                    self.say(&c.name, *cut, x+pad+shown, line+shift, size, fg.fade(a2), 0.);
                }
                if d > 0.01 {
                    let alpha = a2*d;
                    let left = x+pad;
                    let info = y+if used > 1 { 70. } else { 51. };
                    let room = w-2.*pad;
                    let label = facts.map(|f| &f.state).unwrap_or(&c.say);
                    let duration = if self.ageless { 0. } else { (c.when.width*14.+12.).min(room*0.5) };
                    self.say(label, label.fit(0,(room-duration)/15.,self.words_dots(2)), left, info, 15., if busy { status } else { soft }.fade(alpha), 0.);
                    if duration > 0. {
                        self.say(&c.when, c.when.fit(0,duration/14.,self.words_dots(0)),x+w-pad,info,14.,soft.fade(alpha),1.);
                    }
                    if let (Some(f), Some(summary)) = (facts, s) {
                        if f.time.width>0. {
                            self.say(&f.time, f.time.fit(0,room/13.,self.words_dots(0)),left,info+18.,13.,soft.fade(alpha),0.);
                        }
                        let mut bottom=y+h-summary.lines().count() as f32*26.;
                        for (j,(key,title,meta)) in summary.lines().zip(&f.rows) {
                            let child=&self.tree.nodes[j as usize];
                            if child.key!=*key || !crate::depth::allowed(self.tree,j) {continue}
                            let file=child.full==Kind::File;
                            let color=if file {c.hue.sub} else if child.state==State::Quiet {plain(0x00d492)} else {self.ink(child.state)};
                            self.dot(left+4.,bottom+8.,3.5,color.fade(alpha));
                            let trail=(meta.width*13.+8.).min(room*0.45);
                            self.say(title,title.fit(0,(room-trail-14.)/14.,self.words_dots(0)),left+14.,bottom+8.,14.,fg.fade(alpha),0.);
                            self.say(meta,meta.fit(0,trail/13.,self.words_dots(0)),left+room,bottom+8.,13.,color.fade(alpha),1.);
                            bottom+=26.;
                        }
                        if let Some(file) = summary.first().filter(|&file| Some(self.tree.nodes[file as usize].key) == f.preview) {
                            self.preview(file, Rect::new(left, y+96., room, 134.), alpha);
                            self.say(&f.file, f.file.fit(0,room/14.,self.words_dots(1)),left,y+246.,14.,c.hue.sub.fade(alpha),0.);
                        } else if f.summary.width > 0. {
                            self.say(&f.summary, f.summary.fit(0,room/15.,self.words_dots(0)),left,y+92.,15.,c.hue.sub.fade(alpha),0.);
                        } else {
                            self.say(&c.say,c.say.fit(0,room/14.,self.words_dots(0)),left,y+92.,14.,soft.fade(alpha),0.);
                        }
                    }
                }
            }
            Kind::File => {
                let near = self.detail;
                if near < 1. { self.block(Rect::new(x + 1., y + 1., w - 2., 97.), 13., c.hue.card.fade(a * (1. - near)), 0, 0., false) }
                if near > 0. {
                    let big = w * z > 104.;
                    // A cached or just-finished picture can have exactly the same key.
                    // Never consult the cache for a name-only row.
                    let place = if !crate::depth::allowed(self.tree, i) { None } else {
                        self.thumbs.place(self.frame, Ask { light: self.light, key: o.key ^ ((self.light as u64) << 63) ^ (o.time as u64).rotate_left(20), near: big, view: self.in_view(o.r), logo: false, path: o.path.clone(), name: o.name.clone(), hue: o.hue })
                    };
                    let (mut x1, mut y1, mut x2, mut y2) = (self.x(x + 1.), self.y(y + 1.), self.x(x + w - 1.), self.y(y + 98.));
                    if self.still { (x1, y1, x2, y2) = (whole_px(x1), whole_px(y1), whole_px(x2), whole_px(y2)) }
                    let at = [x1, y1, x2 - x1, y2 - y1];
                    let ink = fg.fade(a * near);
                    self.scene.boxes.push(match place {
                        Some((large, p)) => Boxy { at, from: [0., 0., 1., 1.], fill: ink, line: 0, shape: [13. * z, 0., p as f32, (LARGE.0 as f32 / at[2]).log2().clamp(0., 2.)], kind: if large { 4 } else { 2 } },
                        None => Boxy { at, from: [0.; 4], fill: plain(ROW).fade(a * near), line: 0, shape: [13. * z, 0., 0., 1.], kind: 0 },
                    });
                }
                // Names come in at about 45%, as the drawing has them. Before that, a busy one has its dot in the middle.
                let q = self.names * near;
                if q <= 0. { if busy { self.dot(x + w / 2., y + 125., dot_r, status.fade(a)) } return self.finish(i, a) }
                let e = if busy { self.dot(x + 17., y + 125., dot_r, status.fade(a * q)); dot_w } else { 0. };
                let size = 14.5f32.max(11. / z).min(23.);
                let room = w - 22. - e;
                if size > 16. {
                    let mut l = [Cut::default(); 2];
                    let n = c.name.wrap(room / size, self.words_dots(2), &mut l);
                    for (k, cut) in l[..n.0].iter().enumerate() { self.say(&c.name, *cut, x + 12. + e, y + 125. + (k as f32 - (n.0 as f32 - 1.) / 2.) * size * 1.08, size, fg.fade(a * q), 0.) }
                } else {
                    let k = ease((16. - size) / 1.5);
                    let size = size.min(room / c.name.width * 0.995).max(13.);
                    let cut = c.name.fit(0, room / size, self.words_dots(2));
                    self.say(&c.name, cut, x + 12. + e, y + 125. - 9. * k, size, fg.fade(a * q), 0.);
                    if k > 0. { self.say(&c.say, Self::whole(&c.say), x + 12. + e, y + 136., 12., soft.fade(a * q * k), 0.) }
                }
            }
            Kind::More => {
                let q = self.names;
                self.say(&c.name, Self::whole(&c.name), x + w / 2., cy, 15.5f32.max(11.2 / z).min(26.).min((w - 14.) / c.name.width.max(0.1)), soft.fade(a * q), 0.5);
            }
            Kind::Mini => {
                let q = self.names;
                let size = 14f32.max(11. * self.scale / z).min(h * 0.8);
                if q > 0. {
                    // How many things it holds goes inside, so it never covers the next name.
                    let more = if self.tree.children(i).next().is_none() { 0. } else { self.say(&c.count, Self::whole(&c.count), x + w - 10., cy, size - 2., soft.fade(a * q), 1.); c.count.width * (size - 2.) + 8. };
                    let cut = c.name.fit(0, (w - 22. - more) / size, self.words_dots(1)); self.say(&c.name, cut, x + 12., cy, size, fg.fade(a * q), 0.) }
            }
        }
        self.finish(i, a)
    }

    fn words_dots(&self, w: usize) -> f32 { self.words.dots[w].width }

    /// From far away a list has only room for its number, not for what it counts.
    fn crowded(&self, c: &Card) -> bool { let h = 25f32.max(17. * self.scale / self.cam.zoom()); c.chats.width * h * 0.6 + h * 0.65 > 200. }

    /// Where the number on a folded card is, if it has one. The same place is drawn and clicked.
    /// A list says its own number up close. From far away it's one small label, "44 done", in the middle of where it was.
    pub fn knob(&self, i: u32) -> Option<Rect> {
        let o = &self.tree.nodes[i as usize];
        let z = self.cam.zoom();
        let list = o.kind == Kind::More;
        if self.tree.overview && matches!(o.kind,Kind::Project|Kind::Area) {return None}
        if self.tree.pair.is_some() && o.kind==Kind::Chat && o.kids.iter().all(|&k|self.tree.nodes[k as usize].full==Kind::File) {return None}
        if o.open || o.kind == Kind::Mini || self.tree.children(i).next().is_none() && !list || z < 0.42 && !list || z < 0.13 || list && self.names >= 0.5 { return None }
        let c = self.cards[i as usize].as_ref()?;
        let n = if list && !self.crowded(c) { &c.chats } else { &c.count };
        let h = 25f32.max(17. * self.scale / z);
        let w2 = h.max(n.width * h * 0.6 + h * 0.65);
        let (x, w) = self.shape(i);
        Some(Rect::new((if list { x + w / 2. } else { x + w }) - w2 / 2., o.r.y + o.r.h / 2. - h / 2., w2, h))
    }

    /// The picked card's outline, and the number on a folded one.
    fn finish(&mut self, i: u32, a: f32) {
        let o = &self.tree.nodes[i as usize];
        let z = self.cam.zoom();
        if self.picked == Some(i) {
            let (x, w) = self.shape(i);
            let e = 2f32.max(2. / z);
            self.block(Rect::new(x - e, o.r.y - e, w + 2. * e, o.r.h + 2. * e), match o.kind { Kind::Chat => 20., Kind::Mini => 9., _ => 14. } + e, 0, self.solid(WORK).fade(1.), 3.4f32.max(2.6 / z), false);
        }
        let (Some(k), Some(c)) = (self.knob(i), &self.cards[i as usize]) else { return };
        let (w2, h, kx, ky) = (k.w, k.h, k.x + k.w / 2., k.y + k.h / 2.);
        let n = if o.kind == Kind::More && !self.crowded(c) { &c.chats } else { &c.count };
        self.block(Rect::new(kx - w2 / 2., ky - h / 2., w2, h), h / 2., self.solid(BG).fade(a), self.solid(FAINT).fade(a), 1.4f32.max(1. / z), false);
        self.say(n, Self::whole(n), kx, ky, h * 0.6, self.solid(FG).fade(a), 0.5);
    }
}

#[cfg(test)]
mod tests {
    use super::short;
    #[test]
    fn a_far_off_list_says_a_number_and_what_it_counts() {
        for (name, n, says) in [("2,999 older chats", 2999, "2999 older"), ("1 file, 10 gone", 11, "1 file"), ("308 finished, 12 stopped", 320, "308 done"), ("26 more pictures", 26, "26 pics"), ("1 more picture", 1, "1 pic"), ("8 gone", 8, "8 gone"), ("1 older chat", 1, "1 older"), ("7 more folders", 7, "7 folders")] { assert_eq!(short(name, n), says) }
    }
}
