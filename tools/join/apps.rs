//! Fills the Apps tab, and passes on what he does there. Desk Control and the test program both include this file, so
//! what's tested is what runs. It needs `crate::DeskWindow` to use ui/apps.slint.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use desk_tools::Log;
use desk_tools::apps::list::{App, Icon, Opened, Page, Remove};
use desk_tools::apps::starts::{How, Start};
use desk_tools::apps::{self, Ask, News, Where};
use desk_tools::disk::day::Day;
use desk_tools::program::Picture;
use slint::{ComponentHandle, Image, Model, Rgba8Pixel, SharedPixelBuffer, SharedString, Weak};

use super::steady::{fill, show as show_steady};
use crate::{AppFact, InstalledRow, Apps, DeskWindow};

thread_local! {
    static STATE: RefCell<Option<Rc<AppList>>> = const { RefCell::new(None) };
}

const OLD: i32 = 1;
const UNKNOWN: i32 = 2;
/// The tab This PC's Startup button opens.
pub const STARTS: i32 = 3;
const BACKGROUND: i32 = 4;

pub fn revisit(ui: &DeskWindow) {
    let apps = ui.global::<Apps>();
    if apps.get_has_priority() && apps.get_tab() == BACKGROUND {
        apps.invoke_priority_refresh();
    }
}

pub struct AppList {
    ui: Weak<DeskWindow>,
    log: Log,
    ask: Box<dyn Fn(Ask)>,
    /// Opens a folder in File Explorer. A test puts its own here.
    show: Box<dyn Fn(&str) -> Result<(), String>>,
    preview: bool,
    pub today: Cell<Day>,
    s: RefCell<State>,
}

#[derive(Default)]
struct State {
    fixture_visit: usize,
    /// None until the first answer.
    page: Option<Page>,
    pictures: HashMap<String, Image>,
    sort: Sort,
    chosen: String,
    /// A switch he just used, until Windows' own answer is here.
    switched: Option<(String, bool)>,
    going: Vec<String>,
    /// The one he's being asked about.
    /// Its ID, name, and uninstaller, as they were when he was asked.
    sure: Option<(String, String, Remove)>,
}

struct Sort {
    by: i32,
    up: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Sort { by: 1, up: false }
    }
}

/// Show what's installed for as long as the answer is kept. Dropping it stops everything.
pub fn start(ui: &DeskWindow, at: Where, log: Log, show: impl Fn(&str) -> Result<(), String> + 'static) -> apps::Apps {
    // The wide selection draws a 54px icon. The same cached source serves both layouts.
    let rem = ui.global::<Apps>().get_rem();
    let size = ((rem * 1.35).max(54.0) * ui.window().scale_factor()).ceil() as usize;
    let window = ui.as_weak();
    let engine = apps::Apps::start(at, log.clone(), size, move |news| {
        let _ = show_steady(&window, move |_| {
            if let Some(a) = STATE.with(|s| s.borrow().clone()) {
                a.heard(news);
            }
        });
    });
    // Its first answer waits for this thread, so the page is always wired before it comes.
    connect(ui, log, engine.asker(), show);
    engine
}

/// Wire the page. `ask` gets everything he does.
pub fn connect(ui: &DeskWindow, log: Log, ask: impl Fn(Ask) + 'static, show: impl Fn(&str) -> Result<(), String> + 'static) -> Rc<AppList> {
    connect_page(ui, log, ask, show, false)
}

pub fn connect_fixture(ui: &DeskWindow, log: Log) -> Rc<AppList> {
    connect_page(ui, log, |_| {}, |_| Err("File Explorer is outside this preview.".into()), true)
}

fn connect_page(ui: &DeskWindow, log: Log, ask: impl Fn(Ask) + 'static, show: impl Fn(&str) -> Result<(), String> + 'static, preview: bool) -> Rc<AppList> {
    let a = Rc::new(AppList { ui: ui.as_weak(), log, ask: Box::new(ask), show: Box::new(show), preview, today: Cell::new(Day::today()), s: Default::default() });
    STATE.with(|s| *s.borrow_mut() = Some(a.clone()));
    let page = ui.global::<Apps>();
    macro_rules! on {
        ($set:ident, |$a:ident $(, $arg:ident)*| $body:expr) => {{
            let $a = a.clone();
            page.$set(move |$($arg),*| $body);
        }};
    }
    on!(on_tab_picked, |a, tab| a.tab(tab));
    on!(on_find_changed, |a, _text| a.fresh());
    on!(on_sort_picked, |a, by| a.sort(by));
    on!(on_choose, |a, id| a.choose(&id));
    on!(on_step, |a, by| a.step(by));
    if !preview {
        on!(on_uninstall, |a| a.uninstall());
        on!(on_go_ahead, |a| a.go_ahead());
        on!(on_keep, |a| a.keep());
        on!(on_open_folder, |a| a.open_folder());
        on!(on_starts_picked, |a, on| a.starts(on));
    }
    page.set_find("".into());
    a.say("", false);
    a.list();
    a
}

impl AppList {
    pub fn delayed_fixture(self: &Rc<Self>, fail: bool) {
        let count = {
            let mut state = self.s.borrow_mut();
            state.fixture_visit += 1;
            state.fixture_visit
        };
        self.heard(News::Checking(true));
        let apps = self.clone();
        slint::Timer::single_shot(std::time::Duration::from_secs(3), move || {
            if apps.s.borrow().fixture_visit != count { return; }
            apps.show_fixture();
            if fail { apps.heard(News::Wrong("It isn't installed any more.".into())); }
            apps.heard(News::Checking(false));
        });
    }

    pub fn show_fixture(&self) {
        self.heard(News::Page(fixture_page(self.today.get())));
    }

    pub fn heard(&self, news: News) {
        match news {
            News::Checking(checking) => {
                if let Some(ui) = self.ui.upgrade() { ui.global::<Apps>().set_checking(checking); }
            }
            News::Page(page) => {
                {
                    let mut s = self.s.borrow_mut();
                    s.page = Some(page);
                    s.switched = None;
                }
                self.list();
            }
            News::Pictures(new) => {
                self.s.borrow_mut().pictures.extend(new.into_iter().map(|(id, p)| (id, image(&p))));
                self.list();
            }
            News::Sizes(sizes) => {
                for a in self.s.borrow_mut().page.iter_mut().flat_map(|p| &mut p.apps) {
                    if let Some((_, bytes)) = sizes.iter().find(|(id, _)| *id == a.id) {
                        (a.bytes, a.counted) = (Some(*bytes), true);
                    }
                }
                self.list();
            }
            News::Uninstalling(id, open) => {
                let mut s = self.s.borrow_mut();
                s.going.retain(|g| *g != id);
                if open {
                    s.going.push(id);
                }
                drop(s);
                self.details();
            }
            News::Uninstalled(name) => {
                self.say(&format!("{name} is uninstalled"), false);
                self.details();
            }
            News::Wrong(why) => {
                self.s.borrow_mut().switched = None;
                self.say(&why, true);
                self.list();
            }
        }
    }

    fn say(&self, text: &str, bad: bool) {
        if let Some(ui) = self.ui.upgrade() {
            let text = if self.preview && text.is_empty() { "Sample inventory" } else { text };
            ui.global::<Apps>().set_said(text.into());
            ui.global::<Apps>().set_said_bad(bad);
        }
    }

    fn tab(&self, tab: i32) {
        if let Some(ui) = self.ui.upgrade() {
            let apps = ui.global::<Apps>();
            if tab == BACKGROUND && !apps.get_has_priority() {
                return;
            }
            apps.set_tab(tab);
            if tab == BACKGROUND {
                apps.invoke_priority_open();
                return;
            }
        }
        self.s.borrow_mut().chosen.clear();
        self.say("", false);
        self.fresh();
    }

    fn sort(&self, by: i32) {
        {
            let sort = &mut self.s.borrow_mut().sort;
            // Names go from A, and the others from the biggest and the latest.
            *sort = Sort { by, up: if sort.by == by { !sort.up } else { by == 0 } };
        }
        self.fresh();
    }

    /// From the top, with nothing chosen: the old choice may not be on the first page.
    fn fresh(&self) {
        self.s.borrow_mut().chosen.clear();
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Apps>().set_first(0);
        }
        self.list();
    }

    /// The rows for the tab, the words typed, and the order.
    fn list(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let apps = ui.global::<Apps>();
        if apps.get_tab() == BACKGROUND {
            return;
        }
        {
            let mut s = self.s.borrow_mut();
            let State { page, pictures, sort, chosen, switched, .. } = &mut *s;
            let Some(page) = page else { return };
            let today = self.today.get();
            let starts = |a: &App| switched.as_ref().filter(|(id, _)| *id == a.id).map_or(a.starts_itself(), |(_, on)| *on);
            let is_old = |a: &App| a.opened.day().is_some_and(|d| today.number() - d.number() > 60);
            let everything = || page.apps.iter().chain(&page.others);
            let on = everything().filter(|a| starts(a)).count();
            let counts = [page.apps.len(), page.apps.iter().filter(|a| is_old(a)).count(), page.apps.iter().filter(|a| a.opened == Opened::Unknown).count(), on];
            fill(apps.get_counts(), counts.map(|n| SharedString::from(n.to_string())).into(), |m| apps.set_counts(m));

            let tab = apps.get_tab();
            let mut rows: Vec<&App> = everything()
                .filter(|a| match tab {
                    OLD => is_old(a),
                    UNKNOWN => a.opened == Opened::Unknown,
                    // What's off stays on the list, so it can be turned on again.
                    STARTS => starts(a) || !a.starts.is_empty(),
                    _ => true,
                })
                .filter(|a| tab == STARTS || !is_other(a))
                .collect();
            let off = rows.iter().filter(|a| !starts(a)).count();
            let shown = rows.len();
            let typed = apps.get_find();
            let find = typed.trim().to_lowercase();
            rows.retain(|a| a.name.to_lowercase().contains(&find));
            order(&mut rows, sort, tab == STARTS, &starts);
            if !rows.iter().any(|a| a.id == *chosen) {
                *chosen = rows.first().map(|a| a.id.clone()).unwrap_or_default();
            }
            let apps_word = |n: usize| if n == 1 { "1 app".to_string() } else { format!("{n} apps") };
            let (count, beside, tip) = if tab == STARTS && find.is_empty() {
                let count = if on == 1 { "1 starts with Windows".into() } else { format!("{on} start with Windows") };
                (count, if off == 0 { String::new() } else { format!("{off} turned off") }, "")
            } else {
                let parts = if page.parts == 1 { "1 supporting part left out".into() } else { format!("{} supporting parts left out", page.parts) };
                (if tab == STARTS { format!("{} of {shown}", rows.len()) } else { apps_word(rows.len()) }, parts, "Runtimes, drivers, and tools other apps need, and Windows' own apps you haven't opened")
            };
            apps.set_count(count.into());
            apps.set_beside(beside.into());
            apps.set_beside_tip(tip.into());
            apps.set_none(match (find.is_empty(), page.apps.is_empty()) {
                (false, _) => format!("No app here is called \"{}\".", typed.trim()).into(),
                (true, true) => "Windows' list of apps can't be read. The log says why.".into(),
                (true, false) => "None.".into(),
            });
            apps.set_sort(sort.by);
            apps.set_up(sort.up);
            fill(apps.get_rows(), rows.iter().map(|a| row(a, today, starts(a), pictures.get(&a.id))).collect(), |m| apps.set_rows(m));
        }
        let most = (apps.get_rows().row_count() as i32 - apps.get_fit()).max(0);
        apps.set_first(apps.get_first().clamp(0, most));
        self.details();
    }

    fn choose(&self, id: &str) {
        self.s.borrow_mut().chosen = id.to_string();
        self.say("", false);
        self.details();
    }

    fn step(&self, by: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let apps = ui.global::<Apps>();
        let rows = apps.get_rows();
        let chosen = self.s.borrow().chosen.clone();
        let Some(at) = (0..rows.row_count()).position(|i| rows.row_data(i).is_some_and(|r| r.id == chosen.as_str())) else { return };
        let to = (at as i32 + by).clamp(0, rows.row_count() as i32 - 1);
        apps.set_first(apps.get_first().clamp((to - apps.get_fit() + 1).max(0), to));
        if let Some(r) = rows.row_data(to as usize) {
            self.choose(&r.id);
        }
    }

    /// What's beside the list.
    fn details(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let (apps, mut s) = (ui.global::<Apps>(), self.s.borrow_mut());
        apps.set_chosen(s.chosen.as_str().into());
        let rows = apps.get_rows();
        let same = s.sure.as_ref().is_some_and(|(id, name, remove)| *id == s.chosen && s.page.as_ref()
            .and_then(|p| p.apps.iter().find(|a| a.id == *id)).is_some_and(|a| a.name == *name && a.remove.as_ref() == Some(remove)));
        if !same {
            s.sure = None;
        }
        let one = (0..rows.row_count()).filter_map(|i| rows.row_data(i)).find(|r| r.id == s.chosen.as_str());
        let app = s.page.as_ref().and_then(|p| p.apps.iter().chain(&p.others).find(|a| a.id == s.chosen));
        let (Some(one), Some(app)) = (one, app) else {
            apps.set_one(InstalledRow::default());
            return;
        };
        let noting = s.page.as_ref().is_some_and(|p| p.noting);
        fill(apps.get_facts(), facts(app, &one, noting), |m| apps.set_facts(m));
        fill(apps.get_sources(), sources(app, &one, noting), |m| apps.set_sources(m));
        apps.set_one(one);
        apps.set_can_uninstall(!self.preview && app.remove.is_some());
        apps.set_can_open(!self.preview && folder(app).is_some());
        apps.set_can_start(!self.preview && (!app.starts.is_empty() || !app.from_store() && app.program.is_some()));
        apps.set_uninstall_tip(if app.from_store() { "Opens this app's page in Windows Settings" } else { "Opens the app's own uninstaller" }.into());
        apps.set_uninstalling(s.going.contains(&s.chosen));
        apps.set_sure(s.sure.is_some());
    }

    fn app(&self) -> Option<App> {
        let s = self.s.borrow();
        s.page.as_ref()?.apps.iter().chain(&s.page.as_ref()?.others).find(|a| a.id == s.chosen).cloned()
    }

    fn uninstall(&self) {
        let Some(app) = self.app() else { return };
        self.say("", false);
        let Some(remove) = app.remove else { return };
        if remove.asks() {
            (self.ask)(Ask::Uninstall { id: app.id, name: app.name, remove });
        } else {
            self.s.borrow_mut().sure = Some((app.id, app.name, remove));
            self.details();
        }
    }

    fn go_ahead(&self) {
        let sure = self.s.borrow_mut().sure.take();
        if let Some((id, name, remove)) = sure {
            (self.ask)(Ask::Uninstall { id, name, remove });
        }
        self.details();
    }

    fn keep(&self) {
        self.s.borrow_mut().sure = None;
        self.details();
    }

    fn open_folder(&self) {
        let Some(folder) = self.app().as_ref().and_then(folder) else { return };
        match (self.show)(&folder) {
            Ok(()) => self.say("", false),
            Err(why) => {
                (self.log)(&format!("FAILED apps, opening a folder: {why}"));
                self.say(&why, true);
            }
        }
    }

    fn starts(&self, on: bool) {
        let id = self.s.borrow().chosen.clone();
        self.s.borrow_mut().switched = Some((id.clone(), on));
        self.say("", false);
        self.list();
        (self.ask)(Ask::Starts { id, on });
    }
}

fn fixture_page(today: Day) -> Page {
    let apps = [
        ("Atlas Editor", Some(760), Opened::Now, Some(true)),
        ("Atlas Viewer", Some(94), Opened::Seen(today.plus(-12)), None),
        ("Sketch Workshop", Some(1540), Opened::Noted(today.plus(-91)), None),
        ("Trail Notebook", Some(46), Opened::Noted(today.plus(-4)), Some(false)),
        ("Photo Workshop", Some(315), Opened::Seen(today.plus(-125)), None),
        ("Parcel Archive", None, Opened::Unknown, None),
        ("Desk Calendar", Some(63), Opened::Unknown, Some(true)),
    ].into_iter().map(|(name, mb, opened, starts)| App {
        id: name.into(), name: name.into(), bytes: mb.map(|mb| mb << 20), counted: false, opened,
        starts: starts.map(|on| Start { entry: name.into(), how: How::App("Run"), on, program: None }).into_iter().collect(),
        folder: None, program: None, icon: Icon::None, remove: None,
    }).collect();
    let task = App {
        id: "start\\archive-index".into(), name: "Archive index at sign-in".into(), bytes: None, counted: false,
        opened: Opened::Unknown, starts: vec![Start {
            entry: "Archive index at sign-in".into(), how: How::Task("\\Archive index at sign-in".into()), on: true, program: None,
        }], folder: None, program: None, icon: Icon::None, remove: None,
    };
    Page { apps, others: vec![task], parts: 2, noting: true }
}

/// Not an installed app, only something that starts with Windows.
fn is_other(a: &App) -> bool {
    a.id.starts_with("start\\")
}

fn folder(a: &App) -> Option<String> {
    a.folder.clone().or_else(|| Some(a.program.as_ref()?.rsplit_once('\\')?.0.to_string()))
}

/// What isn't known always goes last, whichever way it's sorted.
fn order(rows: &mut [&App], sort: &Sort, starts_first: bool, starts: &dyn Fn(&App) -> bool) {
    let name = |a: &App| a.name.to_lowercase();
    // The biggest and the latest have the biggest number.
    let value = |a: &App| match (sort.by, a.opened) {
        (1, _) => a.bytes.map(|b| b as i64),
        (_, Opened::Now) => Some(i64::MAX),
        (_, opened) => opened.day().map(|d| d.number()),
    };
    rows.sort_by(|a, b| {
        let by_name = || name(a).cmp(&name(b));
        let first = if starts_first { starts(b).cmp(&starts(a)) } else { std::cmp::Ordering::Equal };
        first.then_with(|| match (sort.by, value(a), value(b)) {
            (0, ..) if sort.up => by_name(),
            (0, ..) => by_name().reverse(),
            (_, Some(x), Some(y)) if x != y => if sort.up { x.cmp(&y) } else { y.cmp(&x) },
            (_, x, y) => y.is_some().cmp(&x.is_some()).then_with(by_name),
        })
    });
}

/// Under 1,000 MB in MB, the way Windows' own page does it.
fn size(bytes: u64) -> String {
    let mb = bytes as f64 / 1048576.0;
    if mb < 999.5 { format!("{:.0} MB", mb.max(1.0)) } else { format!("{:.1} GB", mb / 1024.0) }
}

fn row(a: &App, today: Day, starts: bool, picture: Option<&Image>) -> InstalledRow {
    // Something that was never installed has no size or date to be missing.
    let not_known = |text: &str| SharedString::from(if is_other(a) { "" } else { text });
    InstalledRow {
        id: a.id.as_str().into(),
        name: a.name.as_str().into(),
        picture: picture.cloned().unwrap_or_default(),
        has_picture: picture.is_some(),
        size: a.bytes.map_or_else(|| not_known("Not given"), |b| size(b).into()),
        size_known: a.bytes.is_some(),
        when: match a.opened {
            Opened::Now => "Open now".into(),
            Opened::Noted(d) | Opened::Seen(d) => d.text(today).into(),
            Opened::Unknown => not_known("Windows can't say"),
        },
        when_known: a.opened != Opened::Unknown,
        starts,
    }
}

fn facts(a: &App, row: &InstalledRow, noting: bool) -> Vec<AppFact> {
    let fact = |label: &str, value: SharedString, note: &str| AppFact { label: label.into(), value, note: note.into() };
    if let (true, Some(s)) = (is_other(a), a.starts.first()) {
        return vec![fact("What it is", s.how.text().into(), s.program.as_deref().unwrap_or(""))];
    }
    let source = match a.opened {
        Opened::Now => "It's running now.",
        Opened::Noted(_) => "From Windows, which only notes apps opened from the Start menu, the taskbar, or a folder.",
        Opened::Seen(_) => "From Rocker, which notes what's running.",
        Opened::Unknown if noting => "Windows hasn’t recorded a launch from Start, the taskbar, or a folder. Rocker hasn’t seen this app running either.",
        Opened::Unknown => "Windows hasn’t recorded a launch from Start, the taskbar, or a folder. Rocker starts checking when you turn on Installed apps.",
    };
    let size = match (a.bytes, a.counted) {
        (Some(_), false) => format!("{}, as the app reported it", row.size).into(),
        (Some(_), true) => format!("{}, added up from its folder", row.size).into(),
        (None, _) => "The app didn't tell Windows its size".into(),
    };
    vec![fact("Last opened", row.when.clone(), source), fact("Size", size, "")]
}

// The wide table already displays all three values. Its inspector explains where they came from.
fn sources(a: &App, row: &InstalledRow, noting: bool) -> Vec<AppFact> {
    if is_other(a) { return facts(a, row, noting); }
    let opened = match a.opened {
        Opened::Now => "Running now",
        Opened::Noted(_) => "Recorded by Windows",
        Opened::Seen(_) => "Seen by Rocker",
        Opened::Unknown if noting => "No launch recorded by Windows or Rocker",
        Opened::Unknown => "No Windows record. Turn on Installed apps to track launches.",
    };
    let size = match (a.bytes, a.counted) {
        (Some(_), false) => "Reported by the app",
        (Some(_), true) => "Measured from the installation folder",
        (None, _) => "No size reported to Windows",
    };
    [("Launch history", opened), ("Size source", size)].into_iter().map(|(label, value)|
        AppFact { label: label.into(), value: value.into(), note: "".into() }).collect()
}

fn image(p: &Picture) -> Image {
    Image::from_rgba8_premultiplied(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&p.rgba, p.size as u32, p.size as u32))
}
