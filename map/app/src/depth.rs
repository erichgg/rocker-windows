//! The information behind a card. Prepared on tree changes, never during a camera glide.
use crate::tree::{Kind, State, Tree, What, NONE};

pub const CHAT_HEAD: f32 = 58.;
pub const CHAT_TEXT: f32 = 118.;
pub fn thumbnail_width(width: f32) -> f32 { ((width - 22. - 76. - 10.) / 3.).clamp(30., 60.) }

#[derive(Default, Clone, Debug, PartialEq)]
pub struct Summary {
    pub working: u32,
    pub waiting: u32,
    pub helpers: u32,
    pub leads: u32,
    pub failed: u32,
    pub children: Vec<u32>,
    pub extra: Vec<u32>,
    pub files: u32,
    pub pictures: u32,
    pub photos: Vec<u32>,
    pub document: Option<u32>,
}

impl Summary {
    fn add(&mut self, tree: &Tree, i: u32, occupied: bool) {
        let n = &tree.nodes[i as usize];
        match n.what {
            What::File | What::Picture | What::Page if !n.gone && (n.path.is_some() || occupied) => {
                self.files += 1;
                if self.extra.len()<6 { self.extra.push(i); }
                if n.what == What::Picture {
                    self.pictures += 1;
                    let at = self.photos.partition_point(|&k| tree.nodes[k as usize].time >= n.time);
                    if at < 3 {
                        self.photos.insert(at, i);
                        self.photos.truncate(3);
                    }
                } else if self.document.is_none_or(|j| n.time > tree.nodes[j as usize].time) {
                    self.document = Some(i);
                }
            }
            What::Helper | What::Chat | What::Session | What::Far | What::Job => {
                self.helpers += 1;
                if n.what!=What::Helper { self.leads+=1; }
                if self.children.len()<3 { self.children.push(i); }
                match n.state {
                    State::Waiting => self.waiting += 1,
                    State::Working => self.working += 1,
                    State::Failed | State::Missed => self.failed += 1,
                    _ => {}
                }
            }
            _ => {}
        }
    }
    /// Status segments for a project box, paired with their indicator colour code.
    pub fn status_parts(&self) -> Vec<(u32, String)> {
        let mut parts = vec![];
        if self.waiting > 0 { parts.push((crate::look::WAIT, format!("{} waiting", self.waiting))) }
        if self.working > 0 { parts.push((crate::look::WORK, format!("{} working", self.working))) }
        if self.failed > 0 { parts.push((crate::look::FAIL, format!("{} failed", self.failed))) }
        if parts.is_empty() && self.helpers > 0 { parts.push((0x00d492, "Finished".to_owned())) }
        parts
    }
    pub fn label(&self, project: bool) -> String {
        let mut parts = vec![];
        if project {
            if self.waiting > 0 { parts.push(format!("{} waiting", self.waiting)) }
            if self.working > 0 { parts.push(format!("{} working", self.working)) }
            if self.failed > 0 { parts.push(format!("{} failed", self.failed)) }
            if parts.is_empty() && self.helpers>0 { parts.push("Finished".to_owned()) }
            return parts.join("  ·  ")
        } else if self.helpers > 0 {
            parts.push(format!("{} helper{}", self.helpers, if self.helpers == 1 { "" } else { "s" }));
        }
        if self.files > 0 { parts.push(format!("{} file{}", self.files, if self.files == 1 { "" } else { "s" })) }
        parts.join("  ·  ")
    }
    pub fn lines(&self) -> impl Iterator<Item=u32> + '_ {
        self.children.iter().copied().chain(self.extra.iter().copied().filter(|&i| Some(i) != self.first() && !self.photos.contains(&i)).take(2))
    }
    pub fn card_height(&self, width:f32) -> f32 {
        let preview = if !self.photos.is_empty() {width*0.61+30.+if self.photos.len()>1 {46.} else {0.}}
            else if self.document.is_some() {30. + CHAT_TEXT} else {0.};
        CHAT_HEAD+12.+preview+if self.helpers>0 {26.} else {0.}+self.lines().count() as f32*27.
    }
    pub fn height(&self) -> f32 {
        let base = if self.first().is_some() { 270. } else { 112. };
        base + self.lines().count() as f32 * 26.
    }
    pub fn first(&self) -> Option<u32> { self.photos.first().copied().or(self.document) }
}

/// Only follow visible branches. Lists and folders keep the same owner. A helper's
/// pictures belong to the helper and its project, never to an unrelated parent chat.
pub fn summaries(tree: &Tree) -> Vec<Option<Box<Summary>>> {
    collect(tree, &[])
}

/// Only box dimensions survive this pass. The visible summaries, search and
/// renderer cannot get at any hidden names, file indices or paths through it.
#[derive(Clone, Copy)]
pub(crate) struct Geometry {
    pub height: f32,
    pub pictures: usize,
    paired_base: f32,
}
impl Geometry {
    pub fn of(s: &Summary) -> Self {
        Self { height: s.height(), pictures: s.photos.len(), paired_base: s.card_height(0.) }
    }
    pub fn paired(self, width: f32) -> f32 {
        self.paired_base + if self.pictures > 0 { width * 0.61 } else { 0. }
    }
}

pub(crate) fn reserve(tree: &Tree, held: &[Option<bool>]) -> std::collections::HashMap<u32, Geometry> {
    collect(tree, held).into_iter().enumerate().filter_map(|(i,s)| {
        s.map(|summary| (i as u32, Geometry::of(&summary)))
    }).collect()
}

fn collect(tree: &Tree, held: &[Option<bool>]) -> Vec<Option<Box<Summary>>> {
    let mut result: Vec<Option<Box<Summary>>> = vec![None; tree.nodes.len()];
    if tree.nodes.is_empty() { return result }
    let mut stack = vec![(tree.root, NONE, NONE)];
    while let Some((i, mut project, mut chat)) = stack.pop() {
        let n = &tree.nodes[i as usize];
        let placeholder = held.get(i as usize).copied().flatten();
        if n.hidden && placeholder.is_none() { continue }
        if n.full == Kind::Project {
            project = i;
            chat = NONE;
            result[i as usize] = Some(Box::default());
        } else {
            for owner in [project, chat] {
                if owner != NONE && let Some(entry) = &mut result[owner as usize] { entry.add(tree, i, placeholder.unwrap_or(false)) }
            }
            if n.full == Kind::Chat {
                chat = i;
                result[i as usize] = Some(Box::default());
            }
        }
        stack.extend(n.kids.iter().rev().copied().filter(|&j| tree.included(j)).map(|j| (j, project, chat)));
    }
    result
}

pub fn allowed(tree: &Tree, mut i: u32) -> bool {
    while i != NONE {
        let Some(n) = tree.nodes.get(i as usize) else { return false };
        if n.hidden { return false }
        i = n.par;
    }
    true
}

pub fn status(state: State, stopped: bool) -> &'static str {
    match state {
        State::Working => "Working",
        State::Waiting => "Waiting for you",
        State::Asked => "Asked and carried on",
        State::Failed => "Failed",
        State::Missed => "Missed",
        State::Quiet if stopped => "Stopped",
        State::Quiet => "Finished",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn newest_pictures_are_bounded_and_held_back_with_their_parent() {
        let mut t=Tree::default();
        let root=t.add(NONE,"pc",What::Pc,Kind::Pc,"PC".into(),0.);
        let p=t.add(root,"proj",What::Project,Kind::Project,"Harbor".into(),0.);
        let c=t.add(p,"chat",What::Chat,Kind::Chat,"Drafts".into(),0.);
        let h=t.add(c,"helper",What::Helper,Kind::Chat,"Inbox".into(),0.);
        t.nodes[h as usize].state=State::Waiting;
        let l=t.add(h,"list",What::List,Kind::More,"Pictures".into(),0.);
        for n in [4,3,7,6,1] {
            let j=t.add(l,&format!("img{n}"),What::Picture,Kind::File,"image.png".into(),0.);
            t.nodes[j as usize].time=n;
            t.nodes[j as usize].path=Some("image.png".into());
        }
        let v=summaries(&t);
        let a=v[p as usize].as_ref().unwrap();
        assert_eq!(a.photos.iter().map(|&i| t.nodes[i as usize].time).collect::<Vec<_>>(),[7,6,4]);
        assert_eq!((a.files,a.waiting),(5,1));
        assert!(v[c as usize].as_ref().unwrap().photos.is_empty());
        assert_eq!(v[c as usize].as_ref().unwrap().helpers,1);
        t.nodes[h as usize].hidden=true;
        assert!(!allowed(&t,l));
        let v=summaries(&t);
        assert_eq!(v[p as usize].as_ref().unwrap().files,0);
        assert!(v[h as usize].is_none());
        assert_eq!(v[c as usize].as_ref().unwrap().helpers,0);
    }
}

use crate::{Main, Point, app::{App, Unheld}, open::Act, steer::Place};
use slint::{ComponentHandle, Model};
use std::cell::Cell;

impl Unheld {
    /// Whether he's still where the names left him. Zoomed out, only the view counts. Up close he may have picked something else.
    pub(crate) fn still(&self, now: &Place) -> bool {
        let (a, b) = (&self.left, now);
        let view = a.cam.origin == b.cam.origin && a.cam.zoom() == b.cam.zoom();
        view && (!self.out || (a.pair, a.laptop, a.happening, a.moving, a.picked, &a.over) == (b.pair, b.laptop, b.happening, b.moving, b.picked, &b.over))
    }
}

impl App {
    pub(crate) fn depth_target(&self) -> Option<u32> {
        self.picked.filter(|&i| allowed(&self.tree,i))
    }

    /// Only a requested panel owns the camera when its subject disappears.
    pub(crate) fn up_close(&self) -> bool { self.steer.panel.is_some() }

    /// What he was up close to isn't to be seen any more. The view goes out to the project it's in, or to all of them. `way` is
    /// that thing and all it's in, nearest first. It isn't a step of his, so Back and Forward don't have it.
    pub(crate) fn step_out(&mut self, way: &[u64]) {
        let project = way.iter().filter_map(|&k| self.tree.find(k)).find(|&i| self.tree.nodes[i as usize].full == Kind::Project && allowed(&self.tree, i));
        let (back, ahead) = (self.steer.back.clone(), self.steer.ahead.clone());
        self.steer.before = None;
        match project { Some(i) => self.visit(i), None => self.everything() }
        (self.steer.back, self.steer.ahead, self.steer.before) = (back, ahead, None);
    }

    /// A card and all it's in, nearest first.
    pub(crate) fn keys_up(&self, i: u32) -> Vec<u64> { self.tree.path_up(i).into_iter().map(|j| self.tree.nodes[j as usize].key).collect() }

    /// What he typed isn't kept: it can be the name of something that's private by the time it's needed.
    pub(crate) fn unheld_at(&self, mut place: Place, cards: Vec<(u64, Point)>) -> Unheld {
        (place.finding, place.typed, place.hit, place.peek) = (false, String::new(), None, None);
        Unheld { place, left: self.place(), pair: self.tree.pair, overview: self.tree.overview, cards, out: false, way: vec![] }
    }

    /// The names are back, and he went nowhere meanwhile. He's up close to the same card, or as near to it as he may be.
    pub(crate) fn up_close_again(&mut self, u: Unheld) {
        // What he was up close to isn't his to see any more, or it's out of the map. `way` was made when it was still there.
        if !u.way.first().and_then(|&k| self.tree.find(k)).is_some_and(|i| allowed(&self.tree, i)) { return self.step_out(&u.way) }
        let now = self.place();
        self.put_back(Place { sidebar: now.sidebar, light: now.light, finding: now.finding, typed: now.typed, hit: now.hit, peek: now.peek, ..u.place }, false, false);
        if self.up_close() && self.depth_target().is_none() { self.step_out(&u.way) }
    }

    pub(crate) fn depth_link(&mut self, i: u32) {
        if !allowed(&self.tree,i) { return }
        let action=if self.tree.nodes[i as usize].what.works() { Act::Reads } else { Act::Library };
        self.act(action,i);
    }

    fn focal_node(&self, i: u32, level: i32) -> Option<u32> {
        let t=&self.tree;
        if !allowed(t,i) { return None }
        let n=&t.nodes[i as usize];
        if level==1 {
            return t.path_up(i).into_iter().find(|&j| t.nodes[j as usize].full==Kind::Project)
                .or_else(|| t.shown.iter().copied().find(|&j| t.nodes[j as usize].full==Kind::Project && allowed(t,j)))
                .or(Some(i))
        }
        if level==3 && matches!(n.what,What::File|What::Picture|What::Page) { return Some(i) }
        let subject=t.path_up(i).into_iter().find(|&k| t.nodes[k as usize].full==Kind::Chat)
            .or_else(|| t.branch(i).into_iter().find(|&k| t.nodes[k as usize].full==Kind::Chat && allowed(t,k)))
            .unwrap_or(i);
        let file=t.summaries.get(subject as usize).and_then(Option::as_deref).and_then(Summary::first);
        Some(if level==3 { file.unwrap_or(subject) } else { subject })
    }

    pub(crate) fn zoom_level(&mut self, level: i32, node: Option<u32>) {
        self.steer.peek=None;
        let node=node.or_else(||self.depth_target());
        // An explicit View choice supersedes the preview saved while records
        // were unavailable, even when the fallback has the same camera.
        if level==0 {
            self.unheld = None;
            self.steer.before = None;
            self.everything();
            return
        }
        let mid=Point::new(self.size.0/2.,self.size.1/2.);
        let Some(i)=node.or(self.picked).or_else(||self.under(mid))
            .or_else(|| self.tree.shown.iter().copied().find(|&i|self.tree.nodes[i as usize].kind==Kind::Project))
            .and_then(|i|self.focal_node(i,level)) else { return };
        if level==1 { self.unheld = None; self.visit(i); return }
        // Reading is a preview. Keep the projection, visible frame, and folds intact.
        if !allowed(&self.tree, i) { return }
        self.unheld = None;
        self.leave();
        self.moved();
        self.still_point();
        self.hand = crate::hand::Hand::new(self.hand.cam);
        self.mark_pick(Some(i));
        self.steer.panel=Some(level);
    }
}

thread_local! {
    static CURRENT: Cell<Option<(u32,u64,i32,bool)>> = const { Cell::new(None) };
    static MEDIA: Cell<Option<(u64,i64,bool)>> = const { Cell::new(None) };
    static REQUEST: Cell<u64> = const { Cell::new(0) };
}

fn model<T: Clone + 'static>(v: Vec<T>) -> slint::ModelRc<T> {
    slint::ModelRc::new(slint::VecModel::from(v))
}

fn excerpt(item: &mut crate::FocusItem, text: &str) {
    if item.code {
        let mut lines = Vec::new();
        for (i, line) in text.lines().take(8).enumerate() {
            let mut parts: Vec<crate::CodePart> = Vec::new();
            // The panel is only an excerpt. Bound the number of Slint elements even for minified code.
            let line = line.chars().take(120).collect::<String>().replace('\t', "    ");
            crate::excerpt::tokens(&line, |part, tone| {
                use crate::excerpt::Tone;
                let tone=match tone { Tone::Keyword => 1, Tone::Number => 2, Tone::Comment => 3, _ => 0 };
                if let Some(last) = parts.last_mut().filter(|s| s.tone == tone) {
                    last.value.push_str(part);
                } else {
                    parts.push(crate::CodePart { value: part.into(), tone });
                }
            });
            lines.push(crate::CodeRow { number: (i+1) as i32, parts: model(parts) });
        }
        item.lines=model(lines);
    } else {
        let body=crate::excerpt::body(text);
        if body!=text.trim_start() {
            item.heading=text.trim_start().lines().next().unwrap_or("").trim_start_matches('#').trim().into();
        }
        item.excerpt=body.trim().into();
    }
}

#[cfg(test)]
#[test]
fn panels_show_the_heading_and_keep_the_code_columns() {
    let mut report=crate::FocusItem::default();
    excerpt(&mut report, "# A title\n\nOne body.");
    assert_eq!(report.heading,"A title");
    assert_eq!(report.excerpt,"One body.");
    let mut code=crate::FocusItem{code:true,..Default::default()};
    excerpt(&mut code, "fn run() {\n    return 42;\n}");
    let second=code.lines.row_data(1).unwrap();
    assert_eq!(second.number,2);
    assert_eq!(second.parts.iter().map(|span|span.value.to_string()).collect::<String>(),"    return 42;");
    assert!(second.parts.iter().any(|span|span.tone==1));
    assert!(second.parts.iter().any(|span|span.tone==2));
}

fn load(ui: &Main, n: crate::tree::Node, request: u64, reading: bool) {
    let weak=ui.as_weak();
    std::thread::spawn(move || {
        let mut text=String::new();
        let mut photo=None;
        let mut dimensions=String::new();
        if let Some(path)=crate::open::place(&n) {
            let end=path.extension().and_then(|s|s.to_str()).unwrap_or("").to_ascii_lowercase();
            if crate::pictures::is(&end) {
                crate::pictures::begin();
                let (w,h)=if reading {(1900,1200)}else{(1100,720)};
                photo=crate::pictures::large(&path,w,h);
                if let Some((w,h))=crate::pictures::size(&path) { dimensions=format!("{w} × {h}"); }
            } else if let Some(s)=crate::thumbs::words(&path,if reading {60_000} else {6000}) {
                text=s;
            }
        }
        let _=weak.upgrade_in_event_loop(move |ui|{
            if REQUEST.get()!=request || ui.get_depth()<2 { return }
            if let Some((px,w,h))=photo {
                let buffer=slint::SharedPixelBuffer::clone_from_slice(&px,w,h);
                ui.set_focus_size(dimensions.into());
                ui.set_focus_image(slint::Image::from_rgba8(buffer));
                ui.set_focus_picture(true);
                ui.set_focus_body(Default::default());
            } else {
                ui.set_focus_picture(false);
                if !ui.get_focus_code() && crate::excerpt::body(&text)!=text.trim_start() {
                    let heading=text.trim_start().lines().next().unwrap_or("").trim_start_matches('#').trim();
                    ui.set_focus_heading(heading.into());
                    ui.set_focus_body(crate::excerpt::body(&text).into());
                } else {
                    ui.set_focus_body(if text.is_empty() { "This file has no preview.".into() } else { text.into() });
                }
            }
        });
    });
}

fn clear_media(ui: &Main) -> u64 {
    let request=REQUEST.get().wrapping_add(1);
    REQUEST.set(request);
    MEDIA.set(None);
    ui.set_focus_size(Default::default());
    ui.set_focus_heading(Default::default());
    ui.set_focus_picture(false);
    ui.set_focus_image(Default::default());
    ui.set_focus_body(Default::default());
    request
}

/// One update on entering or leaving a level, or when the picked record changes.
/// No timer, redraw loop, or disk access on the render thread.
pub fn show(ui: &Main, a: &App) {
    let subject=(a.up_close() && !a.steer.finding && !a.steer.happening && !ui.get_library())
        .then(||a.depth_target()).flatten();
    let level=subject.and(a.steer.panel).unwrap_or(if a.steer.moving || !a.steer.compact {1} else {0});
    if ui.get_depth()!=level { ui.set_depth(level) }
    let t=&a.tree;
    let stamp=subject.map(|i|(a.grown,t.nodes[i as usize].key,level,a.light));
    if CURRENT.replace(stamp)==stamp { return }
    ui.set_focus_name(Default::default());
    ui.set_focus_info(Default::default());
    ui.set_focus_project(Default::default());
    ui.set_focus_time(Default::default());
    ui.set_focus_logo(-1);
    ui.set_focus_main(-1);
    ui.set_focus_code(false);
    ui.set_focus_items(Default::default());
    ui.set_focus_helpers(Default::default());
    ui.set_focus_shots(Default::default());
    ui.set_focus_panels(Default::default());
    ui.set_focus_file(Default::default());
    ui.set_focus_node(-1);
    let Some(i)=subject.and_then(|i|a.focal_node(i,level)).filter(|&i|allowed(t,i)) else {
        clear_media(ui);
        return
    };
    let n=&t.nodes[i as usize];
    let route=t.path_up(i);
    let owner=route.iter().copied().find(|&j|t.nodes[j as usize].full==Kind::Chat).unwrap_or(i);
    let chat=&t.nodes[owner as usize];
    let project=route.iter().copied().find(|&j|t.nodes[j as usize].full==Kind::Project).unwrap_or(owner);
    let p=&t.nodes[project as usize];
    let [r,g,b]=crate::look::lch(if a.light {0.43} else {0.8},0.1,p.hue);
    ui.set_focus_tint(slint::Color::from_rgb_u8(r,g,b));
    ui.set_focus_project(p.title().into());
    ui.set_focus_logo(crate::library::map_logo(p));
    ui.set_focus_node(i as i32);
    ui.set_focus_name(n.title().into());
    ui.set_focus_time(chat.when.as_str().into());
    let status_id=|state| match state {State::Waiting=>1, State::Working=>2, State::Failed|State::Missed=>3,_=>0};
    ui.set_focus_status(status_id(chat.state));
    ui.set_focus_info(if level==3 {chat.name.as_str().into()} else {status(chat.state,chat.stopped).into()});
    let file=if matches!(n.what,What::Picture|What::File|What::Page){Some(i)}
        else {t.summaries[i as usize].as_deref().and_then(Summary::first)};
    let mut rows=vec![];
    let mut helpers=vec![];
    let mut shots=vec![];
    let mut panels=vec![];
    let mut next: Vec<_>=chat.kids.iter().rev().copied().filter(|&k|t.included(k)).collect();
    while let Some(j)=next.pop() {
        let c=&t.nodes[j as usize];
        if c.hidden {continue}
        if matches!(c.what,What::Folder|What::List) {
            next.extend(c.kids.iter().rev().copied().filter(|&k|t.included(k)));
            continue
        }
        let helper=c.full==Kind::Chat;
        if !helper && c.full!=Kind::File {continue}
        let tag=if helper {status(c.state,c.stopped)} else {c.what.word()};
        let info=if c.when.is_empty(){tag.into()} else {slint::format!("{tag}  ·  {}",c.when)};
        let photo=c.what==What::Picture;
        let code=!helper && !photo && crate::excerpt::kind(&c.name)!="Report";
        let item=crate::FocusItem{n:j as i32,name:c.name.as_str().into(),info,age:c.when.as_str().into(),helper,photo,code,status:status_id(c.state),..Default::default()};
        if helper { helpers.push(item); continue }
        if level==2 && !c.gone && c.path.is_some() {
            if photo { shots.push(item.clone()); }
            else if !panels.iter().any(|f:&crate::FocusItem|f.code==code) { panels.push(item.clone()); }
        }
        rows.push(item);
    }
    shots.sort_by_key(|e| std::cmp::Reverse(t.nodes[e.n as usize].time));
    shots.truncate(3);
    // Other pictures stay in the list if the strip has no space for them.
    rows.retain(|e| Some(e.n as u32)==file || !shots.iter().any(|s|s.n==e.n));
    panels.sort_by_key(|item|!item.code);
    let excerpts: Vec<_>= [&shots,&panels].into_iter().flat_map(|items|items.iter().enumerate())
        .map(|(k,row)|(k,t.nodes[row.n as usize].clone())).collect();
    ui.set_focus_items(model(rows));
    ui.set_focus_helpers(model(helpers));
    ui.set_focus_shots(model(shots));
    ui.set_focus_panels(model(panels));
    if !excerpts.is_empty() {
        let weak=ui.as_weak();
        std::thread::spawn(move || {
            crate::pictures::begin();
            for (row,node) in excerpts {
                let Some(path)=crate::open::place(&node) else {continue};
                let picture=node.what==What::Picture;
                let (photo,text)=if picture {
                    (crate::pictures::small(&path,164,104,false),String::new())
                } else { (None,crate::thumbs::words(&path,2048).unwrap_or_default()) };
                let _=weak.upgrade_in_event_loop(move |ui| {
                    if CURRENT.get()!=stamp {return}
                    let items=if picture {ui.get_focus_shots()} else {ui.get_focus_panels()};
                    let Some(mut item)=items.row_data(row) else {return};
                    if let Some(px)=photo {
                        item.preview=slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(&px,164,104));
                    } else if !picture {excerpt(&mut item,&text)}
                    items.set_row_data(row,item);
                });
            }
        });
    }
    if let Some(j)=file.filter(|&j|allowed(t,j)) {
        let file=&t.nodes[j as usize];
        ui.set_focus_main(j as i32);
        ui.set_focus_code(file.what!=What::Picture && crate::excerpt::kind(&file.name)!="Report");
        ui.set_focus_file(file.name.as_str().into());
        let key=Some((file.key,file.time,level==3));
        if level==2 && file.what!=What::Picture && ui.get_focus_panels().row_count()>0 {
            clear_media(ui);
            return
        }
        if MEDIA.get()==key { return }
        let request=clear_media(ui);
        MEDIA.set(key);
        ui.set_focus_picture(file.what==What::Picture);
        ui.set_focus_body("Loading…".into());
        load(ui,file.clone(),request,level==3);
    } else {
        clear_media(ui);
        ui.set_focus_body(if n.say.is_empty() {"No files in this chat yet.".into()} else {n.say.as_str().into()});
    }
}

/// Number of distinct chats active in each elapsed hour since local midnight.
/// The five-minute joins in Day cannot bridge a whole missing hour. A clock
/// change can give a day 23 or 25 hours. Never infer activity from a file date.
pub type Hours = std::collections::HashMap<u64, [u32; 25]>;
pub fn hours(tree: &Tree, day: &crate::day::Day, now: i64) -> Hours {
    let mut projects = Hours::new();
    let mut seen = std::collections::HashSet::new();
    for span in &day.spans {
        let Some(i) = tree.find(span.chat) else { continue };
        if !allowed(tree,i) || tree.on_laptop(i) || span.from > now { continue }
        let Some(project) = tree.path_up(i).into_iter().find(|&j| tree.nodes[j as usize].full == Kind::Project) else { continue };
        let from = span.from.max(day.start);
        let end = span.until.unwrap_or(now).min(now);
        if end < from { continue }
        let start_hour = (from - day.start) / 3600;
        let end_hour = ((end - 1).max(from) - day.start) / 3600;
        for hour in start_hour..=end_hour.min(24) {
            if seen.insert((span.chat, hour)) {
                projects.entry(tree.nodes[project as usize].key).or_default()[hour as usize] += 1;
            }
        }
    }
    projects
}

#[test]
fn only_count_each_visible_chat_once_per_hour() {
    use crate::day::{Span, Day};
    let mut t = Tree::default();
    let root=t.add(NONE,"pc",What::Pc,Kind::Pc,"PC".into(),0.);
    let p=t.add(root,"p",What::Project,Kind::Project,"Harbor".into(),0.);
    let c=t.add(p,"c",What::Chat,Kind::Chat,"Design".into(),0.);
    let chat=t.nodes[c as usize].key;
    let day=Day { start:0, spans:vec![
        Span {chat,from:30,until:Some(3600)}, Span {chat,from:300,until:Some(3500)},
        Span {chat,from:7200,until:None},
    ]};
    assert_eq!(&hours(&t, &day, 11000)[&t.nodes[p as usize].key][..5], &[1,0,1,1,0]);
    t.nodes[p as usize].hidden=true;
    assert!(hours(&t, &day, 11000).is_empty());
}
