//! The Roadmap: the map's third view. It shows what's planned, who it waits for, and when, as a list or a calendar.
//! Local plans are saved on the reader thread. An explicitly supplied file is read-only.

pub mod list;
mod local;
pub mod plan;

use crate::app::App;
use crate::open::Act;
use crate::tree::{Tree, What};
use crate::{Ink, Main, Road, RoadChoice, RoadDetail, RoadPart};
use list::{Clock, Kept, List, Stamp, State, Trouble};
use plan::{AGENDA, Board, DAY, Here, MONTH, Map, PARKED, Shown, UPCOMING, VIEWS, WEEK, Widths, many, next, only_a_list, same, short};
use slint::{ComponentHandle, Image, Model, ModelRc, SharedString, VecModel};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

/// What's asked of the reader's thread.
enum Ask { List, Add(local::Draft, bool), Logo(PathBuf) }

#[derive(Clone, Copy, PartialEq, Debug)]
enum Over { Quick, Order, Sort, Filters, Keys, About, Chips, Add }

struct Roadmap {
    ui: slint::Weak<Main>, app: Rc<RefCell<App>>,
    kept: Kept, board: Option<Board>,
    here: Here, back: Vec<Here>, ahead: Vec<Here>,
    shown: Shown, size: (f32, f32), known: HashMap<(u8, Box<str>), f32>,
    over: Option<(Over, f32, f32)>, on: i32, drawer: bool,
    reader: Option<Sender<Ask>>, logos: HashMap<PathBuf, Option<Image>>, timer: slint::Timer, minute: i64,
}
thread_local! { static ROADMAP: RefCell<Option<Rc<RefCell<Roadmap>>>> = const { RefCell::new(None) }; }
fn roadmap() -> Option<Rc<RefCell<Roadmap>>> { ROADMAP.with_borrow(Clone::clone) }
fn with(f: &dyn Fn(&mut Roadmap)) { if let Some(r) = roadmap() && let Ok(mut r) = r.try_borrow_mut() { f(&mut r) } }

/// The reader starts only when the view opens.
pub fn wire(ui: &Main, app: &Rc<RefCell<App>>) {
    let r = Roadmap {
        ui: ui.as_weak(), app: app.clone(), kept: Kept::default(), board: None, here: Here::new(Clock::get().today()), back: vec![], ahead: vec![],
        shown: Shown::default(), size: (0., 0.), known: HashMap::new(), over: None, on: -1, drawer: false, reader: None, logos: HashMap::new(), timer: slint::Timer::default(), minute: 0,
    };
    ROADMAP.set(Some(Rc::new(RefCell::new(r))));
    let p = ui.global::<Road>();
    p.on_open(open);
    p.on_run(|s| run(&s));
    p.on_add_plan(|title, day, time, project| with(&|r| r.add(&title, &day, &time, &project)));
    p.on_typed(|s| with(&|r| r.type_in(&s)));
    p.on_narrowed(|s| with(&|r| { r.here.narrow = s.to_string(); r.here.folded = false; r.show() }));
    p.on_menu(|what, x, y| with(&|r| r.menu(&what, x, y)));
}

/// Direct launches show Upcoming even after the last visit ended on a filtered list or dialog.
pub fn launch(calendar: bool) {
    with(&|r| {
        r.remember();
        r.here = Here { calendar, ..Here::new(Clock::get().today()) };
        r.over = None;
        r.drawer = false;
        r.on = -1;
        r.top();
    });
    open();
}

/// Reapply the map's privacy decisions even if the list file hasn't changed.
pub fn heard() {
    with(&|r| { r.settle(); r.show() });
}

/// Opens it over whatever's there.
pub fn open() {
    let Some(r) = roadmap() else { return };
    let Some(ui) = r.borrow().ui.upgrade() else { return };
    if !ui.get_library() && (ui.get_peeking() || ui.get_finding() || ui.get_menu_open()) { ui.invoke_shut() }
    if ui.get_library() && !ui.get_roadmap() { crate::library::switch(&ui, false) }
    ui.set_roadmap(true);
    ui.set_library(true);
    {
        let mut r = r.borrow_mut();
        r.look();
        r.timer.start(slint::TimerMode::Repeated, Duration::from_secs(4), || {
            let Some(r) = roadmap() else { return };
            let Ok(mut r) = r.try_borrow_mut() else { return };
            // Stop checking the file while another view is active.
            if !r.ui.upgrade().is_some_and(|u| u.get_roadmap()) { r.timer.stop(); return }
            r.look();
            if Clock::get().now / 60 != r.minute { r.settle(); r.show() }
        });
        r.settle();
        r.show();
    }
    ui.invoke_focus_map();
    ui.window().request_redraw();
}

/// Called before each frame: a window of another size needs the page cut again.
pub fn sized(ui: &Main) {
    if !ui.get_roadmap() { return }
    let (s, k) = (ui.window().size(), ui.window().scale_factor());
    let now = (s.width as f32 / k, s.height as f32 / k);
    with(&|r| if r.size != now {
        if !r.adding() { r.over = None }
        r.show();
        ui.window().request_redraw()
    });
}

/// The picture command waits for either content or an explanation before saving the frame.
pub fn ready() -> bool { roadmap().is_some_and(|r| { let r = r.borrow(); r.kept.asked && r.logos.values().all(Option::is_some) && r.ui.upgrade().is_some_and(|ui| !ui.global::<Road>().get_saving_plan()) }) }

fn run(s: &str) {
    // Leaving needs the window without this being held.
    let Some(r) = roadmap() else { return };
    let Some(ui) = r.borrow().ui.upgrade() else { return };
    let (verb, rest) = s.split_once('/').unwrap_or((s, ""));
    match verb {
        "map" => crate::library::switch(&ui, false),
        "library" => crate::library::open(None),
        "report" => {
            let to = { let r = r.borrow(); r.here.open.as_ref().and_then(|id| r.board.as_ref()?.visible_item(id)?.report.clone()) };
            if let Some(p) = to { crate::library::open(Some(crate::library::Ask::Piece(p.into()))) }
        }
        "chat" => open_chat(&ui, &r, rest),
        _ => { r.borrow_mut().command(verb, rest); if verb != "new" && ui.global::<Road>().get_typing() != 0 { ui.invoke_focus_map() } }
    }
    ui.window().request_redraw();
}

/// The same way the map opens it, and only a chat that's on the map.
fn open_chat(ui: &Main, r: &Rc<RefCell<Roadmap>>, id: &str) {
    let (app, key) = { let r = r.borrow(); (r.app.clone(), r.board.as_ref().and_then(|b| Some(b.map.chats.get(&b.visible_item(id)?.open_chat.as_ref()?.id)?.0))) };
    let i = key.and_then(|k| {
        let a = app.borrow();
        a.tree.find(k).filter(|&i| !a.tree.nodes[i as usize].gone && crate::depth::allowed(&a.tree, i))
    });
    match i { Some(i) => app.borrow_mut().act(Act::Open, i), None => app.borrow_mut().steer.said = Some(("That chat isn’t on the map any more.".into(), true)) }
    crate::app::show(ui, &app.borrow());
}

/// Every key comes here while the Roadmap shows. True if it was used.
pub fn key_down(ui: &Main, k: &str, ctrl: bool, alt: bool) -> bool {
    use slint::platform::Key;
    let is = |key: Key| k == SharedString::from(key).as_str();
    let low = k.to_ascii_lowercase();
    if ui.get_roadmap() && roadmap().is_some_and(|r| r.borrow().adding()) {
        if is(Key::Escape) { run("close"); return true }
        // Leave editing keys and Enter with the focused field.
        return ctrl && matches!(low.as_str(), "1" | "2" | "3" | "n")
    }
    if ctrl && low == "3" { open(); return true }
    if !ui.get_roadmap() || ctrl && matches!(low.as_str(), "1" | "2") { return false }
    let Some(r) = roadmap() else { return false };
    let p = ui.global::<Road>();
    let typing = p.get_typing();
    let go = |s: &str| { run(s); true };
    // Drop the shared borrow before Escape or an arrow changes the menu.
    let overlay = r.borrow().over;
    if let Some(over) = overlay {
        let menu = !matches!(over.0, Over::Keys | Over::About | Over::Chips);
        if is(Key::Escape) || !menu && is(Key::Return) { r.borrow_mut().over = None }
        else if menu && (is(Key::UpArrow) || is(Key::DownArrow) || is(Key::Tab)) { let mut r = r.borrow_mut(); r.step(if is(Key::UpArrow) { -1 } else { 1 }) }
        else if menu && (is(Key::Return) || k == " ") { let c = { let r = r.borrow(); p.get_choices().row_data(r.on.max(0) as usize) }; if let Some(c) = c.filter(|_| r.borrow().on >= 0) { return go(&c.code) } }
        with(&|r| r.show());
        return true
    }
    if ctrl && low == "n" && p.get_local_plan() { return go("new") }
    if ctrl && matches!(low.as_str(), "k" | "f") || typing == 0 && k == "/" { p.set_ask_search(p.get_ask_search() + 1); return true }
    if alt && is(Key::LeftArrow) { return go("back") }
    if alt && is(Key::RightArrow) { return go("forward") }
    if ctrl || alt { return false }
    if is(Key::Escape) {
        let (open, parked, query, drawer) = { let r = r.borrow(); (r.here.open.is_some(), r.here.parked.clone(), !r.here.query.is_empty(), r.drawer) };
        if typing == 2 { return go("sideClear") }
        if drawer { return go("toggleNav") }
        if open { return go("dismiss") }
        if let Some(p) = parked { return go(&format!("project/{p}")) }
        if query { return go("clearSearch") }
        if typing != 0 { ui.invoke_focus_map() }
        return true
    }
    if typing == 2 { return is(Key::Return) && match r.borrow().shown.groups.first().map(|g| g.code.clone()) { Some(c) => { drop(slint::invoke_from_event_loop(move || run(&c))); true } None => true } }
    if is(Key::PageUp) || is(Key::PageDown) { let n = if is(Key::PageUp) { -1 } else { 1 }; let cal = r.borrow().calendar(); return go(&format!("{}/{n}", if cal { "move" } else { "page" })) }
    if typing == 1 && !is(Key::Return) && !is(Key::DownArrow) { return false }
    let mut r = r.borrow_mut();
    if is(Key::Return) || k == " " { r.enter(); drop(r); if typing != 0 { ui.invoke_focus_map() } return true }
    let by = if is(Key::UpArrow) { (0, -1) } else if is(Key::DownArrow) { (0, 1) } else if is(Key::LeftArrow) { (-1, 0) } else if is(Key::RightArrow) { (1, 0) } else { return false };
    r.walk(by.0, by.1);
    drop(r);
    if typing != 0 { ui.invoke_focus_map() }
    true
}

impl Roadmap {
    fn calendar(&self) -> bool { self.here.calendar && !only_a_list(self.here.view) }
    fn adding(&self) -> bool { matches!(self.over, Some((Over::Add, _, _))) }
    fn writable(&self) -> bool {
        !list::external() && self.kept.asked && match self.kept.trouble {
            Some(Trouble::Missing) => self.kept.list.is_none(),
            None => self.kept.list.as_ref().is_some_and(|l| !l.sample && l.unread == 0),
            _ => false,
        }
    }

    fn add(&self, title: &str, day: &str, time: &str, project: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        let p = ui.global::<Road>();
        if !self.adding() || p.get_saving_plan() { return }
        if !self.writable() { p.set_plan_error("The list changed. Check it before saving again.".into()); return }
        match local::Draft::new(title, day, time, project) {
            Err(message) => p.set_plan_error(message.into()),
            Ok(draft) => {
                p.set_plan_error("".into());
                if self.reader.as_ref().is_some_and(|r| r.send(Ask::Add(draft, self.kept.list.is_none())).is_ok()) {
                    p.set_saving_plan(true);
                } else { p.set_plan_error("Couldn’t save the plan. Reopen Roadmap.".into()) }
            }
        }
    }

    fn saved(&mut self, result: Result<List, &'static str>, day: chrono::NaiveDate) {
        let Some(ui) = self.ui.upgrade() else { return };
        let p = ui.global::<Road>();
        p.set_saving_plan(false);
        match result {
            Err(message) => p.set_plan_error(message.into()),
            Ok(list) => {
                let added = list.items.last().map(|i| format!("on/{day}/{}", i.id));
                if self.adding() {
                    self.over = None;
                    self.remember();
                    self.here = Here { calendar: self.calendar(), range: self.here.range, hidden: self.here.hidden, ..Here::new(day) };
                }
                self.kept.take(Ok(list), Clock::get().now);
                self.settle();
                self.show();
                // Bring the saved time into view even when the current hour is far away.
                if let Some(e) = self.shown.events.iter().find(|e| Some(e.code.as_str()) == added.as_deref()) {
                    p.set_plan_y(e.y);
                    p.set_plan_reveal(p.get_plan_reveal() + 1);
                } else { self.top() }
                if ui.get_roadmap() { ui.invoke_focus_map() }
            }
        }
    }

    /// Asks the reader whether the file is any newer.
    fn look(&mut self) {
        if self.reader.is_none() { self.reader = Some(reader(self.ui.clone())) }
        if let Some(r) = &self.reader { let _ = r.send(Ask::List); }
    }
    /// What the list says, by the clock and the map as they are now.
    fn settle(&mut self) {
        let clock = Clock::get();
        self.minute = clock.now / 60;
        let Some(list) = self.kept.list.clone() else { self.board = None; return };
        let map = self.map(&list);
        self.board = Some(Board::new(list, clock, map));
    }
    fn map(&mut self, list: &List) -> Map {
        let a = self.app.borrow();
        let mut m = Map {
            chats: chats(&a.tree), held: a.trust.no_privacy || (a.saved.is_some() && crate::save::names_held() != 0),
            incomplete: a.saved.is_some() || a.trust.no_records || a.trust.keep_saved || crate::window::stale_at().is_some(),
            projects: HashMap::new(),
        };
        let mut asked = vec![];
        for p in &list.projects {
            let k = same(&p.name);
            let Some(n) = a.tree.nodes.iter().find(|n| n.what == What::Project && !n.hidden && !n.gone && same(&n.name) == k) else { continue };
            let c = crate::look::lch(0.76, 0.14, n.hue);
            let logo = n.logo.as_deref().and_then(|l| l.lines().map(PathBuf::from).find(|p| p.is_file()));
            let image = logo.and_then(|l| match self.logos.get(&l) { Some(i) => i.clone().filter(|i| i.size().width > 0), None => { asked.push(l); None } });
            m.projects.insert(k, (slint::Color::from_rgb_u8(c[0], c[1], c[2]), image));
        }
        for l in asked { if let Some(r) = &self.reader { let _ = r.send(Ask::Logo(l.clone())); self.logos.insert(l, None); } }
        m
    }
    fn arrive(&mut self, got: Result<List, Trouble>) {
        if self.kept.take(got, Clock::get().now) { self.settle(); self.show() }
    }

    fn remember(&mut self) { self.back.push(self.here.clone()); if self.back.len() > 100 { self.back.remove(0); } self.ahead.clear() }
    fn top(&self) { if let Some(ui) = self.ui.upgrade() { let p = ui.global::<Road>(); p.set_to_top(p.get_to_top() + 1) } }
    /// Choose a matching day after the view or filters change.
    fn seek(&mut self) {
        if !self.calendar() { return }
        let Some(b) = &self.board else { return };
        let found = b.found(&self.here);
        let (from, to) = Board::range(&self.here);
        if found.iter().any(|p| p.days(from, to).next().is_some()) { return }
        if let Some(d) = found.iter().find_map(|p| p.day) { self.here.day = d }
    }
    fn type_in(&mut self, s: &str) {
        if self.here.query.is_empty() { self.remember() }
        self.here.query = s.into();
        self.here.open = None; self.here.page = 0;
        self.seek(); self.top(); self.show();
    }

    fn command(&mut self, verb: &str, rest: &str) {
        if self.adding() && (verb != "close" || self.ui.upgrade().is_some_and(|ui| ui.global::<Road>().get_saving_plan())) { return }
        let n: i64 = rest.parse().unwrap_or(0);
        let today = Clock::get().today();
        let over = self.over.take();
        self.on = -1;
        // Overlay commands preserve navigation history.
        match verb {
            "close" => {
                self.show();
                if let Some(ui) = self.ui.upgrade() { ui.invoke_focus_map() }
                return
            }
            "new" => {
                if self.writable() && let Some(ui) = self.ui.upgrade() {
                    let p = ui.global::<Road>();
                    p.set_plan_day(if self.calendar() { self.here.day } else { today }.to_string().into());
                    p.set_plan_error("".into());
                    self.over = Some((Over::Add, 0., 0.));
                }
                return self.show()
            }
            "keys" | "status" | "chips" => { let what = match verb { "keys" => Over::Keys, "status" => Over::About, _ => Over::Chips }; if over.map(|o| o.0) != Some(what) { self.over = Some((what, 0., 0.)) } return self.show() }
            "toggleNav" => { if self.size.0 < 900. { self.drawer = !self.drawer } else { self.here.hidden = !self.here.hidden } return self.show() }
            "back" | "forward" => {
                let back = verb == "back";
                let Some(h) = (if back { self.back.pop() } else { self.ahead.pop() }) else { return self.show() };
                let was = std::mem::replace(&mut self.here, h);
                if back { self.ahead.push(was) } else { self.back.push(was) }
                return self.show()
            }
            "fold" => { self.here.folded = !self.here.folded; return self.show() }
            "enter" => return self.enter(),
            _ => {}
        }
        self.remember();
        let was = self.here.clone();
        let h = &mut self.here;
        match verb {
            "view" => {
                let view = VIEWS.iter().position(|v| *v == rest).unwrap_or(UPCOMING);
                *h = Here { view, scope: was.scope, calendar: was.calendar, range: was.range, by_owner: was.by_owner, order: was.order, hidden: was.hidden, ..Here::new(today) };
                self.drawer = false;
            }
            "group" => { h.by_owner = rest == "Owner"; h.pick.clear(); h.narrow.clear(); h.folded = false; h.quick = 0 }
            "quick" => { h.quick = n as usize; h.folded = false }
            "order" => { h.order = n as usize; h.folded = false }
            "sideClear" => { h.narrow.clear(); h.quick = 0; h.folded = false; if was.narrow.is_empty() && was.quick == 0 { h.query.clear(); h.pick.clear(); h.span = 0; h.work = 0 } }
            "choose" => if let Some(i) = h.pick.iter().position(|p| p == rest) { h.pick.remove(i); } else { h.pick.push(rest.into()) },
            "sort" => { h.sort = n as usize; h.down = false }
            "col" => {
                let k = n as usize;
                if k == 0 && matches!(h.sort, 0 | 5) { h.sort = 5 - h.sort; h.down = false } else { h.down = h.sort == k && !h.down; h.sort = k }
            }
            "span" => h.span = n as usize,
            "work" => h.work = n as usize,
            "clear" | "reset" => { h.pick.clear(); h.span = 0; h.work = 0; if verb == "reset" { h.query.clear(); h.narrow.clear(); h.quick = 0 } }
            "clearSearch" => h.query.clear(),
            "page" => { let to = h.page as i64 + n; if to < 0 || to >= self.shown.of as i64 { self.back.pop(); return self.show() } h.page = to as usize }
            "scope" => {
                h.scope = match rest { "mine" => plan::Scope::Mine, "team" => plan::Scope::Team, _ => plan::Scope::All };
                h.pick.clear();
                h.narrow.clear();
                h.parked = None;
                h.quick = 0;
            }
            "layout" => h.calendar = rest == "calendar",
            "range" => h.range = match rest { "Month" => MONTH, "Week" => WEEK, _ => DAY },
            "today" => h.day = today,
            "day" => if let Ok(d) = rest.parse() { h.day = d; h.range = if h.range == DAY { AGENDA } else { DAY } },
            "agenda" => h.range = AGENDA,
            "move" => h.day = match h.range { DAY | AGENDA => next(h.day, n), WEEK => next(h.day, 7 * n), _ => { let m = chrono::Months::new(1); if n < 0 { h.day.checked_sub_months(m) } else { h.day.checked_add_months(m) }.unwrap_or(h.day) } },
            "project" => h.parked = (h.parked.as_deref() != Some(rest)).then(|| rest.into()),
            "pick" => h.open = (h.open.as_deref() != Some(rest)).then(|| rest.into()),
            // From the calendar: that day, with the item open.
            "on" => if let Some((d, id)) = rest.split_once('/') { if let Ok(d) = d.parse() { h.day = d } h.range = AGENDA; h.open = Some(id.into()) },
            "dismiss" => h.open = None,
            _ => {}
        }
        // Whatever changes which items there are closes the one that's open.
        if !matches!(verb, "pick" | "on" | "sort" | "col" | "quick" | "order" | "project") { self.here.open = None }
        if !matches!(verb, "pick" | "on" | "dismiss" | "page" | "project" | "quick" | "order" | "sideClear") { self.here.page = 0 }
        if matches!(verb, "choose" | "span" | "work" | "view" | "layout" | "reset" | "clear" | "clearSearch") { self.seek() }
        if self.here == was { self.back.pop(); }
        if !matches!(verb, "pick" | "dismiss" | "quick" | "order" | "group" | "sideClear") { self.top() }
        self.show();
        if self.here.open.is_some() && matches!(verb, "pick" | "on") { self.reveal() }
    }
    /// Once it's laid out, so its height is known.
    fn reveal(&self) {
        let u = self.ui.clone();
        slint::Timer::single_shot(Duration::ZERO, move || if let Some(ui) = u.upgrade() { let p = ui.global::<Road>(); p.set_reveal(p.get_reveal() + 1); ui.window().request_redraw() });
    }
    /// Enter opens the selected date or first row, or closes an open row.
    fn enter(&mut self) {
        if self.calendar() && self.here.range != AGENDA { let d = self.here.day; return self.command("day", &d.to_string()) }
        let to = if let Some(id) = &self.here.open { Some(format!("pick/{id}")) } else { self.shown.rows.iter().find(|r| !matches!(r.kind, 0 | 4 | 6)).map(|r| r.code.to_string()) };
        if let Some((v, r)) = to.as_deref().and_then(|c| c.split_once('/')) { self.command(v, r) }
    }
    /// The arrow keys: a day at a time on the calendar, and a line at a time everywhere else, over the pages.
    fn walk(&mut self, across: i64, down: i64) {
        if self.calendar() && self.here.range != AGENDA { self.here.day = next(self.here.day, across + 7 * down); return self.show() }
        if down == 0 { return }
        let Some(b) = &self.board else { return };
        let ids: Vec<String> = if self.here.view == PARKED || self.calendar() { self.shown.rows.iter().filter(|r| matches!(r.kind, 1 | 3 | 5)).filter_map(|r| r.code.strip_prefix("pick/").map(Into::into)).collect() } else { b.found(&self.here).iter().map(|p| p.id.clone()).collect() };
        if ids.is_empty() { if let Some(r) = self.shown.rows.first().map(|r| r.code.to_string()).and_then(|c| c.split_once('/').map(|(a, b)| (a.to_string(), b.to_string()))) { self.command(&r.0, &r.1) } return }
        let to = match self.here.open.as_ref().and_then(|o| ids.iter().position(|i| i == o)) {
            Some(i) => { let to = i as i64 + down; if to < 0 || to >= ids.len() as i64 { return } to as usize }
            None => { let first = self.shown.rows.iter().find(|r| matches!(r.kind, 1 | 3 | 5)).and_then(|r| r.code.strip_prefix("pick/")); ids.iter().position(|i| Some(i.as_str()) == first).unwrap_or(0) }
        };
        self.command("pick", &ids[to]);
    }

    fn menu(&mut self, what: &str, x: f32, y: f32) {
        let what = match what { "quick" => Over::Quick, "order" => Over::Order, "sort" => Over::Sort, _ => Over::Filters };
        self.over = if self.over.map(|o| o.0) == Some(what) { None } else { Some((what, x, y)) };
        self.on = -1;
        self.show();
    }
    fn step(&mut self, by: i32) {
        let c = self.choices();
        let n = c.len() as i32;
        if n == 0 { return }
        for _ in 0..n { self.on = (self.on + by).rem_euclid(n); if !c[self.on as usize].head && !c[self.on as usize].line { return } }
    }
    fn choices(&self) -> Vec<RoadChoice> {
        let h = &self.here;
        let head = |t: &str| RoadChoice { text: t.into(), head: true, ..Default::default() };
        let line = || RoadChoice { line: true, ..Default::default() };
        let list = |verb: &str, names: &[&str], on: usize| names.iter().enumerate().filter(|n| !n.1.is_empty()).map(|(i, t)| RoadChoice { code: format!("{verb}/{i}").into(), text: (*t).into(), on: i == on, ..Default::default() }).collect::<Vec<_>>();
        let mut v = vec![];
        match self.over.map(|o| o.0) {
            Some(Over::Quick) => { v.push(head("Show groups with")); v.extend(list("quick", &plan::QUICK, h.quick)) }
            Some(Over::Order) => { v.push(head("Sort groups by")); v.extend(list("order", &["Most items", "Name"], h.order)) }
            Some(Over::Sort) => if h.view == PARKED { v.push(head("Sort projects by")); v.extend(list("sort", &["Most checks", "", "Name"], h.sort)) } else { v.push(head("Sort items by")); v.extend(list("sort", &plan::SORTS, h.sort)) },
            Some(Over::Filters) => {
                if !only_a_list(h.view) && h.view != plan::MISSED { v.push(head("Date")); v.extend(list("span", &plan::SPANS, h.span)); v.push(line()) }
                v.push(head("Work"));
                v.extend(list("work", &plan::WORK, h.work));
                if h.narrowed() { v.push(line()); v.push(RoadChoice { code: "clear".into(), text: "Clear filters".into(), ..Default::default() }) }
            }
            _ => {}
        }
        v
    }

    fn dialog(&self) -> (&'static str, Vec<RoadPart>) {
        let part = |a: &str, b: &str| RoadPart { head: a.into(), text: b.into() };
        match self.over.map(|o| o.0) {
            Some(Over::Keys) => ("Keyboard shortcuts", [("Map, Library, Roadmap", "Ctrl 1, 2, 3"), ("Search", "Ctrl K or /"), ("Choose a line or a day", "Arrow keys"), ("Open it", "Enter"), ("Change the page, month, week, or day", "Page Up and Page Down"), ("Back or forward", "Alt ← and Alt →"), ("Close", "Esc")].map(|(a, b)| part(a, b)).into()),
            Some(Over::Chips) => { let h = &self.here; ("Filters that are on", h.pick.iter().map(|p| part(p, "")).chain((h.span > 0).then(|| part(plan::SPANS[h.span], ""))).chain((h.work > 0).then(|| part(plan::WORK[h.work], ""))).collect()) }
            Some(Over::About) => ("About this list", self.about()),
            Some(Over::Add) => ("Add a plan", vec![]),
            _ => ("", vec![]),
        }
    }
    /// Where everything here comes from, what wasn't read, and what's left out.
    fn about(&self) -> Vec<RoadPart> {
        let part = |a: String, b: String| RoadPart { head: a.into(), text: b.into() };
        let location = if list::external() { part("Read-only list".into(), "PC_MAP_ROADMAP".into()) }
            else { part("On this PC".into(), r"%LOCALAPPDATA%\Rocker Map\roadmap.json".into()) };
        let Some(l) = self.kept.list.as_ref() else { return vec![part(self.nothing(), String::new()), location] };
        let c = Clock::get();
        let mut v = vec![location];
        if let Some(t) = self.kept.trouble { v.push(part(format!("{}. What’s here was read at {}.", t.why(), said_at(self.kept.at, c)), String::new())) }
        for s in l.sources.values() {
            let last = s.last().map(|t| said_at(t, c));
            v.push(part(s.name.clone(), match (s.read, last) {
                (_, None) => "Not read yet".into(),
                (true, Some(t)) => format!("{} · read at {t}{}", many(s.items as usize, "item"), if l.old(s, c.now) { ", so it’s out of date" } else { "" }),
                (false, Some(t)) => format!("Not read: {}. Its {} are from {t}", s.why.as_deref().unwrap_or("no reason was given").trim_end_matches('.'), many(s.items as usize, "item")),
            }));
            for (p, why) in &s.parts_not_read { v.push(part(format!("{p}, from {}", s.name), format!("Not read: {why}"))) }
            for (what, n) in &s.left_out { v.push(part(format!("Left out of {}", s.name), format!("{what}: {n}"))) }
        }
        let n = |s: State| l.items.iter().filter(|i| i.state == s).count();
        v.push(part("Switched off".into(), many(n(State::Off), "item")));
        v.push(part("Settled in the last 14 days".into(), many(n(State::Done), "item")));
        if l.unread > 0 { v.push(part("This Map couldn’t make sense of".into(), many(l.unread, "item"))) }
        for w in &l.not_covered { v.push(part("Not here yet".into(), w.clone())) }
        v
    }

    /// Why there's nothing here at all. A PC with no list has nothing wrong with it.
    fn nothing(&self) -> String { match self.kept.trouble { Some(Trouble::Missing) => "There’s no list on this PC yet".into(), Some(t) => t.why().into(), None => "Reading the list…".into() } }
    /// What the foot says: the last read, and whatever's wrong with it.
    fn footing(&self, p: &Road) {
        let c = Clock::get();
        let (mut at, mut more, mut bad, mut foot) = ("Not read yet".to_string(), String::new(), self.kept.trouble.is_some(), String::new());
        if let Some(l) = self.kept.list.as_ref() {
            if let Some(t) = l.last_read() { at = format!("Last read at {}", c.at(t).format("%H:%M")) }
            let day = l.last_read().map_or(c.today(), |t| c.at(t).date());
            let finds = l.sources.get("finds").and_then(|s| s.last()).map(|t| format!("Finds checked at {}", said_at(t, c)));
            more = if l.sample { format!("Sample data · {}", short(day, c.today())) } else if day != c.today() { short(day, c.today()) } else { finds.unwrap_or_default() };
            let mut wrong: Vec<String> = l.sources.values().filter(|s| !s.read).map(|s| if s.last().is_none() { format!("{} not read yet", s.name) } else { format!("{} not read: {}", s.name, s.why.as_deref().unwrap_or("no reason was given").trim_end_matches('.')) }).collect();
            wrong.extend(l.sources.values().filter(|s| s.read).flat_map(|s| s.parts_not_read.iter().map(move |(p, w)| format!("{p} not read: {w}"))));
            if l.out_of_date(c.now) { more = "This list is out of date".into(); bad = true }
            bad |= !wrong.is_empty();
            foot = if wrong.is_empty() { missing(&l.not_covered) } else { wrong.join(" · ") };
        }
        if let Some(t) = self.kept.trouble { more = t.why().into(); foot = if self.kept.list.is_some() { format!("{}. What’s here was read at {}.", t.why(), said_at(self.kept.at, c)) } else { String::new() } }
        let none = self.kept.list.is_none() && self.kept.trouble.is_none_or(|t| t == Trouble::Missing);
        if none {
            bad = false;
            more = String::new();
            if self.writable() { at = "Local plans".into(); more = "Add a plan · Ctrl+N".into() }
            else if self.kept.asked { at = "No list yet".into() }
        }
        p.set_read_none(none);
        let set = |was: SharedString, now: &str, f: &dyn Fn(SharedString)| if was != now { f(now.into()) };
        set(p.get_read_at(), &at, &|s| p.set_read_at(s));
        set(p.get_read_more(), &more, &|s| p.set_read_more(s));
        set(p.get_foot(), &foot, &|s| p.set_foot(s));
        p.set_read_bad(bad);
        p.set_foot_bad(bad);
    }

    /// Puts everything on the page that isn't there already.
    fn show(&mut self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let p = ui.global::<Road>();
        let (s, k) = (ui.window().size(), ui.window().scale_factor());
        self.size = (s.width as f32 / k, s.height as f32 / k);
        let (w, high) = self.size;
        if w >= 900. { self.drawer = false }
        // Before the first read there's only the empty page.
        let empty = self.board.is_none().then(|| Board::new(Default::default(), Clock::get(), Map::default()));
        let mut now = {
            let mut app = self.app.borrow_mut();
            let mut shape = |s: &str, weight: usize| app.wide(s, weight);
            self.board.as_ref().or(empty.as_ref()).unwrap().show(&mut self.here, w, high, &mut Widths { known: &mut self.known, shape: &mut shape })
        };
        p.set_local_plan(self.writable());
        if empty.is_some() && !self.writable() {
            (now.none, now.none_code, now.none_text) = (self.nothing(), String::new(), String::new());
            // Nothing's wrong and nothing waits for anybody, so nothing is in those colors either.
            now.can_calendar = false;
            for v in &mut now.views { if v.ink != Ink::Blue { v.ink = Ink::Mut } }
        }
        if self.writable() && self.here.view == UPCOMING && !self.here.narrowed() && self.here.scope != plan::Scope::Team
            && self.kept.list.as_ref().is_none_or(|l| l.items.is_empty()) && !now.none.is_empty() {
            now.none = "No plans yet".into();
            now.none_code = "new".into();
            now.none_text = "Add a plan".into();
        }
        self.footing(&p);
        let h = &self.here;
        let new = |s: &str| SharedString::from(s);
        let was = &self.shown;
        fn put<T: Clone + PartialEq + 'static>(was: &[T], now: &[T], set: impl Fn(ModelRc<T>)) { if was != now { set(ModelRc::new(VecModel::from(now.to_vec()))) } }
        if was.sizes != now.sizes { p.set_m(now.sizes.clone()) }
        put(&was.views, &now.views, |m| p.set_views(m));
        p.set_views_high(now.views_high);
        put(&was.groups, &now.groups, |m| p.set_groups(m));
        p.set_group_by(if h.by_owner { "Owner" } else { "Project" }.into());
        p.set_groups_name(new(&now.groups_name)); p.set_groups_count(new(&now.groups_count)); p.set_groups_none(new(&now.groups_none)); p.set_groups_shut(h.folded); p.set_quick(new(&now.quick));
        p.set_drawer(self.drawer); p.set_can_back(!self.back.is_empty()); p.set_can_ahead(!self.ahead.is_empty());
        if p.get_query() != h.query.as_str() { p.set_query(new(&h.query)) }
        if p.get_narrow() != h.narrow.as_str() { p.set_narrow(new(&h.narrow)) }
        p.set_scope(h.scope as i32);
        p.set_name(new(&now.name)); p.set_count(new(&now.count)); p.set_can_calendar(now.can_calendar); p.set_calendar(h.calendar); p.set_range(h.range as i32); p.set_sorted(new(&now.sorted));
        put(&was.chips, &now.chips, |m| p.set_chips(m));
        p.set_parked(h.view == PARKED);
        p.set_order(if matches!(h.sort, 0 | 5) { 0 } else { h.sort as i32 }); p.set_order_down(h.down || h.sort == 5);
        p.set_pages(new(if self.calendar() { &now.in_range } else if now.of > 1 { &now.pages } else { "" }));
        p.set_can_page_back(now.page > 0); p.set_can_page_ahead(now.page + 1 < now.of);
        p.set_none(new(&now.none)); p.set_none_code(new(&now.none_code)); p.set_none_text(new(&now.none_text));
        p.set_when(new(&now.when));
        if was.detail != now.detail {
            let d = &now.detail;
            let list = |v: &[RoadPart]| ModelRc::new(VecModel::from(v.to_vec()));
            p.set_detail(RoadDetail { title: d.title.clone(), when: d.when.clone(), tint: d.tint, hint: d.hint.clone(), private: d.private, left: list(&d.left), right: list(&d.right), moves: list(&d.moves), passed: d.passed.clone(), facts: list(&d.facts), how: d.how.clone(), how_icon: d.how_icon.clone(), how_ink: d.how_ink, chat: d.chat.clone(), chat_shown: d.chat_shown, report: d.report.clone() });
        }
        put(&was.rows, &now.rows, |m| p.set_rows(m));
        let (mut y, mut open) = (0., (0., 0.));
        for (i, r) in now.rows.iter().enumerate() { if now.rows.get(i + 1).is_some_and(|n| n.kind == 4) { open = (y, r.height) } y += r.height }
        p.set_rows_high(y); p.set_open_y(open.0); p.set_open_h(open.1);
        put(&was.days, &now.days, |m| p.set_days(m));
        put(&was.hours, &now.hours, |m| p.set_hours(m));
        put(&was.events, &now.events, |m| p.set_events(m));
        p.set_table(now.table); p.set_today_x(now.today_x); p.set_today_w(now.today_w); p.set_now_y(now.now_y);
        self.shown = now;

        let choices = self.choices();
        let c = p.get_choices();
        if !c.iter().eq(choices.iter().cloned()) { p.set_choices(ModelRc::new(VecModel::from(choices))) }
        p.set_choice_at(self.on);
        if let Some((_, x, y)) = self.over { let wide = 246.; p.set_choices_w(wide); p.set_choices_x(if x < 320. { x - 32. } else { x - wide }.clamp(8., (w - wide - 8.).max(8.))); p.set_choices_y(y + 6.) }
        let (title, lines) = self.dialog();
        if p.get_dialog() != title || !p.get_dialog_lines().iter().eq(lines.iter().cloned()) { p.set_dialog_lines(ModelRc::new(VecModel::from(lines))); p.set_dialog(title.into()) }
        let off = self.over.map(|o| o.0) == Some(Over::About) && self.kept.list.as_ref().is_some_and(|l| l.items.iter().any(|i| i.state == State::Off));
        p.set_dialog_go(if off { "Show what’s switched off" } else { "" }.into());
        p.set_dialog_code(if off { "view/Switched off" } else { "" }.into());
    }
}

/// "17:20", or "17:20 on 4 Jan" when that wasn't today.
fn said_at(t: i64, c: Clock) -> String { let t = c.at(t); if t.date() == c.today() { t.format("%H:%M").to_string() } else { format!("{} on {}", t.format("%H:%M"), short(t.date(), c.today())) } }
/// "Dates kept only in notes aren’t here yet".
fn missing(v: &[String]) -> String {
    let low = |s: &str| { let mut c = s.chars(); c.next().map_or(String::new(), |f| f.to_lowercase().chain(c).collect()) };
    match v { [] => String::new(), [a] => format!("{a} aren’t here yet"), [a, b] => format!("{a} and {} aren’t here yet", low(b)), [a, rest @ ..] => format!("{a} and {} more things aren’t here yet", rest.len()) }
}

/// Every chat on the map by T3's own id for it, and whether its card keeps its name to itself.
/// One that's left the map still counts when it kept its name to itself, so its items do too.
fn chats(t: &Tree) -> HashMap<String, (u64, bool)> {
    (0..).zip(&t.nodes).filter_map(|(i, n)| {
        let id = n.id.strip_prefix("chat:")?.split_once(':')?.1;
        let held = !crate::depth::allowed(t, i);
        (held || !n.gone).then(|| (id.to_string(), (n.key, held)))
    }).collect()
}

/// Reads the list and the projects' pictures, away from the window's thread. The same file isn't read twice.
fn reader(ui: slint::Weak<Main>) -> Sender<Ask> {
    let (tx, rx) = channel();
    std::thread::Builder::new().name("roadmap".into()).spawn(move || {
        thread_local! { static SEEN: Cell<Option<Stamp>> = const { Cell::new(None) } }
        for ask in rx {
            match ask {
                Ask::List => {
                    let p = list::file();
                    let now = p.as_deref().and_then(list::stamp);
                    if SEEN.get() == Some(now) { continue }
                    let got = p.as_deref().ok_or(Trouble::Unreadable).and_then(list::read);
                    // One that was being replaced is asked for again.
                    SEEN.set((got != Err(Trouble::Unreadable)).then_some(now));
                    if ui.upgrade_in_event_loop(move |ui| { with(&|r| r.arrive(got.clone())); ui.window().request_redraw() }).is_err() { return }
                }
                Ask::Add(draft, first) => {
                    let day = draft.day;
                    let result = list::file().filter(|_| !list::external()).ok_or("No local plan folder is available.")
                        .and_then(|p| local::save(&p, &draft, first));
                    SEEN.set(None);
                    if ui.upgrade_in_event_loop(move |ui| {
                        with(&|r| r.saved(result.clone(), day));
                        ui.window().request_redraw()
                    }).is_err() { return }
                }
                Ask::Logo(p) => {
                    let got = crate::pictures::large(&p, 64, 64);
                    let _ = ui.upgrade_in_event_loop(move |ui| {
                        let i = got.map(|(px, w, h)| Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(&px, w, h))).unwrap_or_default();
                        with(&|r| { r.logos.insert(p.clone(), Some(i.clone())); if r.logos.values().all(Option::is_some) { r.settle(); r.show() } });
                        ui.window().request_redraw();
                    });
                }
            }
        }
    }).expect("a thread");
    tx
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::{Kind, NONE};

    #[test]
    fn a_hidden_chat_stays_hidden_after_it_leaves_the_map() {
        let mut t = Tree::default();
        let pc = t.add(NONE, "pc", What::Pc, Kind::Pc, "PC".into(), 0.);
        let open = t.add(pc, "open", What::Project, Kind::Project, "Open".into(), 0.);
        let shut = t.add(pc, "shut", What::Project, Kind::Project, "Shut".into(), 0.);
        t.nodes[shut as usize].hidden = true;
        for (at, id) in [(open, "chat:e:shown"), (open, "chat:e:gone"), (shut, "chat:e:held"), (shut, "chat:e:held-gone")] {
            let i = t.add(at, id, What::Chat, Kind::Chat, id.into(), 0.);
            t.nodes[i as usize].gone = id.ends_with("gone");
        }
        let c = chats(&t);
        let held = |id: &str| c.get(id).map(|c| c.1);
        assert_eq!([held("shown"), held("gone"), held("held"), held("held-gone")], [Some(false), None, Some(true), Some(true)]);
    }
}
