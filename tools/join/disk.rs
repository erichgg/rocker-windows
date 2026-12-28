//! Connects the Disk tab to scan history and folder actions. The app and test program include this file.
//! It needs `crate::DeskWindow` to use ui/disk.slint.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use desk_tools::Log;
use desk_tools::disk::inside::{Look, Looking, look};
use desk_tools::disk::{self, After, GB, Page, Row, Then, Tint, day::Day};
use rocker_theme::graph;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel, Weak};

use crate::{DeskWindow, Disk, DiskBlock, DiskColumn, DiskInside, DiskPart, DiskRow};

thread_local! {
    static STATE: RefCell<Option<Rc<Disks>>> = const { RefCell::new(None) };
}

pub struct Disks {
    ui: Weak<DeskWindow>,
    log: Log,
    /// Opens a folder in File Explorer. A test puts its own here.
    show: Box<dyn Fn(&str) -> Result<(), String>>,
    fixture: RefCell<Option<PathBuf>>,
    s: RefCell<State>,
}

#[derive(Default)]
struct State {
    page: Option<Page>,
    empty_note: Option<&'static str>,
    from: Option<usize>,
    /// Every change since that scan, both ways.
    all: Vec<Row>,
    /// What fits the words in the search box, from the whole of the latest scan.
    found: Vec<Row>,
    chosen: String,
    /// The look inside that's going on, and which folder it's for.
    looking: Option<(String, Looking)>,
    /// What looking inside found, until the page is opened again.
    looked: Vec<(String, Vec<(String, u64)>, usize)>,
    said: (String, bool),
}

fn id(r: &Row) -> String {
    if r.loose { r.path.clone() + "|" } else { r.path.clone() }
}

fn gb(v: f64) -> String {
    let text = format!("{v:.1}");
    let (whole, part) = text.split_once('.').unwrap_or((&text, "0"));
    format!("{}.{part} GB", thousands(whole.parse().unwrap_or(0.0)))
}

fn plus(v: f64) -> String {
    let sign = if v < 0.0 { '\u{2212}' } else { '+' };
    format!("{sign}{}", gb(v.abs()))
}

fn counted(n: u64, noun: &str) -> String {
    let ending = if n == 1 { "" } else { "s" };
    format!("{n} {noun}{ending}")
}

fn coverage_part(scan: &disk::scan::Scan, estimate: f64) -> DiskPart {
    let (name, size, tip) = if let Some(c) = &scan.coverage {
        let (name, size, detail) = if let Some(used) = c.used {
            let gap = used.abs_diff(c.counted);
            let name = if used < c.counted { "Scan exceeds used space" } else { "Unaccounted space" };
            (name, disk::as_windows_says(gap), format!("The totals differ by {}.", counted(gap, "byte")))
        } else {
            ("Unaccounted space", "—".into(), "This scan doesn’t show how much space is in use.".into())
        };
        (name, size, format!("Rocker counted {}. {detail} Windows blocked access to {}. Rocker couldn’t verify the sizes of {}.",
            counted(c.counted, "byte"), counted(c.denied, "folder"), counted(c.unverified, "linked file")))
    } else if scan.space.is_some() {
        ("Estimated gap", gb(estimate), "Older scan. This estimate uses rounded sizes.".into())
    } else {
        ("Unaccounted space", "—".into(), "This scan doesn’t show how much space is in use.".into())
    };
    DiskPart { name: name.into(), size: size.into(), tint: tint(Tint::Missing), tip: tip.into() }
}

/// Wire the page. Nothing is read until `open`.
pub fn connect(ui: &DeskWindow, log: Log, show: impl Fn(&str) -> Result<(), String> + 'static) -> Rc<Disks> {
    let d = Rc::new(Disks { ui: ui.as_weak(), log, show: Box::new(show), fixture: Default::default(), s: Default::default() });
    STATE.with(|s| *s.borrow_mut() = Some(d.clone()));
    let disk = ui.global::<Disk>();
    macro_rules! on {
        ($set:ident, |$d:ident $(, $arg:ident)*| $body:expr) => {{
            let $d = d.clone();
            disk.$set(move |$($arg),*| $body);
        }};
    }
    on!(on_from_picked, |d, n| d.compare(n as usize));
    on!(on_way_picked, |d, shrank| d.way(shrank));
    on!(on_find_changed, |d, _text| d.typed());
    on!(on_choose, |d, id| d.choose(&id));
    on!(on_step, |d, by| d.step(by));
    on!(on_open_folder, |d| d.open_folder());
    on!(on_look, |d| d.look());
    on!(on_stop, |d| d.stop());
    on!(on_label_at, |d, i, tall| d.label_at(i as usize, tall));
    d
}

impl Disks {
    /// Read the saved scans and show them. A few small files, so it's done before the page is drawn.
    pub fn open(&self, folder: &Path, home: &Path) {
        *self.fixture.borrow_mut() = None;
        let home = home.to_string_lossy();
        let empty_note = folder.as_os_str().is_empty().then_some("Set disk_scans in settings.json to your scan folder.");
        self.opened(disk::open(folder, &home), &home, disk::space, empty_note);
    }

    pub fn open_fixture(&self, folder: &Path, home: &Path) {
        *self.fixture.borrow_mut() = Some(home.to_owned());
        let home = home.to_string_lossy();
        self.opened(disk::open_sample(folder, &home), &home, || None, Some("No sample scans are available."));
    }

    fn opened(&self, result: std::io::Result<Page>, home: &str, fallback_space: impl FnOnce() -> Option<(u64, u64)>, empty_note: Option<&'static str>) {
        match result {
            Ok(page) => {
                if !page.damaged.is_empty() {
                    (self.log)(&format!("FAILED disk: {} of the saved scans can't be read", page.damaged.len()));
                }
                self.fill_history(page, empty_note);
            }
            Err(e) => {
                (self.log)(&format!("FAILED disk: the saved scans can't be read: {e}"));
                self.fill_history(Page::new(vec![], vec![], fallback_space(), Day::today(), home),
                    Some("The saved scans can't be read. The log says why."));
            }
        }
    }

    /// The page went away, so nothing goes on.
    pub fn leave(&self) {
        self.stop();
    }

    #[allow(dead_code)] // The tools walkthrough supplies pages directly.
    pub fn fill(&self, page: Page) {
        self.fill_history(page, None);
    }

    fn fill_history(&self, page: Page, empty_note: Option<&'static str>) {
        let Some(ui) = self.ui.upgrade() else { return };
        let disk = ui.global::<Disk>();
        let all = holds(&page);
        let before = if page.space.is_some() { "Full at" } else { "The most was" };
        disk.set_full(format!("{before} {} GB", thousands(all)).into());
        let columns = page.columns.iter().enumerate().map(|(i, c)| {
            // The first part is on top, so they're stacked from the last.
            let (mut at, mut blocks) = (0.0, vec![DiskBlock::default(); c.sizes.len()]);
            for (k, size) in c.sizes.iter().enumerate().rev() {
                let to = ((at + size) / all).min(1.0);
                blocks[k] = DiskBlock { from: (at / all).min(1.0) as f32, to: to as f32, tint: tint(page.parts[k].tint) };
                at += size;
            }
            let days = i.checked_sub(1).map_or(0, |b| c.day.number() - page.columns[b].day.number());
            let gap = if days == 1 { "1 day".to_string() } else { format!("{days} days") };
            DiskColumn { day: c.day.text(page.today).into(), gap: gap.into(), blocks: model(blocks), top: (at / all).min(1.0) as f32 }
        });
        disk.set_columns(model(columns.collect()));
        let last = page.columns.last().map(|c| c.sizes.clone()).unwrap_or_default();
        let parts = page.parts.iter().zip(&last).map(|(p, size)| {
            if p.tint == Tint::Missing && let Some(scan) = page.latest() {
                return coverage_part(scan, *size);
            }
            DiskPart {
                name: p.name.as_str().into(),
                size: (thousands(*size) + " GB").into(),
                tint: tint(p.tint),
                tip: SharedString::new(),
            }
        });
        disk.set_parts(model(parts.collect()));
        disk.set_when(page.when().into());
        disk.set_wrong(match page.damaged.as_slice() {
            [] => SharedString::new(),
            [one] => format!("The scan from {} is damaged.", one.text(page.today)).into(),
            more => format!("{} scans are damaged.", more.len()).into(),
        });
        let from = page.before();
        *self.s.borrow_mut() = State { page: Some(page), empty_note, ..Default::default() };
        disk.set_find("".into());
        disk.set_shrank(false);
        match from {
            Some(from) => self.compare(from),
            None => self.list(),
        }
    }

    fn compare(&self, from: usize) {
        {
            let mut s = self.s.borrow_mut();
            let Some(page) = &s.page else { return };
            s.all = page.changes(from);
            s.from = Some(from);
            s.chosen.clear();
        }
        self.first();
        self.list();
    }

    fn way(&self, shrank: bool) {
        if let Some(ui) = self.ui.upgrade() {
            // A search looks through both, so picking one of them is the end of it.
            ui.global::<Disk>().set_find("".into());
            ui.global::<Disk>().set_shrank(shrank);
        }
        self.s.borrow_mut().chosen.clear();
        self.first();
        self.list();
    }

    /// Other words are another list, so it starts from the top with the first of them picked.
    fn typed(&self) {
        self.s.borrow_mut().chosen.clear();
        self.first();
        self.list();
    }

    fn first(&self) {
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Disk>().set_first(0);
        }
    }

    /// The rows for what's picked and typed, and the sentence that goes with them.
    fn list(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let disk = ui.global::<Disk>();
        {
            let mut s = self.s.borrow_mut();
            let State { page: Some(page), empty_note, from, all, found, chosen, said, .. } = &mut *s else { return };
            let sample = self.fixture.borrow().is_some();
            let (shrank, typed) = (disk.get_shrank(), disk.get_find());
            let finding = !typed.trim().is_empty();
            let different = from.is_some_and(|f| page.different_measurement(f));
            let known = from.is_some() && !different;
            let sum = |grew: bool| match all.iter().filter(|r| (r.change > 0.0) == grew).map(|r| r.change).sum::<f64>() {
                _ if !known => String::new(),
                0.0 => "0 GB".into(),
                v => plus(v),
            };
            disk.set_grew_by(sum(true).into());
            disk.set_shrank_by(sum(false).into());
            disk.set_sentence(if sample { page.sample_sentence(*from, !shrank, all) }
                else { page.sentence(*from, !shrank, all) }.into());
            disk.set_from(from.map_or(-1, |f| f as i32));
            *found = page.find(&typed, *from, all);
            let rows: Vec<&Row> = if finding { found.iter().collect() } else { all.iter().filter(|r| (r.change < 0.0) == shrank).collect() };
            if !rows.iter().any(|r| id(r) == *chosen) {
                *chosen = rows.first().map(|r| id(r)).unwrap_or_default();
                // What was said was about the one before.
                *said = Default::default();
            }
            let count = match rows.len() {
                _ if !known && (!finding || page.scans.is_empty()) => String::new(),
                1 => "1 folder".into(),
                n => format!("{n} folders"),
            };
            disk.set_count(count.into());
            let since = if finding { "compared with" } else { "since" };
            disk.set_since(from.filter(|_| known || !finding).map(|f| format!("{since} {}", page.scans[f].day.text(page.today))).unwrap_or_default().into());
            disk.set_none(if finding && !page.scans.is_empty() {
                format!("No folder called \"{}\" is listed in the last scan. It skips small ones.", typed.trim()).into()
            } else if different {
                "Changes need two scans measured the same way. Rocker now counts space on disk.".into()
            } else { match page.scans.len() {
                0 if !page.damaged.is_empty() => "No readable scans. Check the files or restore a copy.".into(),
                0 => empty_note.unwrap_or("No scan has finished. Use rocker-cli scan C:\\ with --out.").into(),
                1 => "What changed shows here after the next scan.".into(),
                _ => format!("Nothing {} by half a GB.", if shrank { "shrank" } else { "grew" }).into(),
            } });
            let rows = rows.iter().map(|r| DiskRow {
                id: id(r).into(),
                name: r.name.as_str().into(),
                place: r.place.as_str().into(),
                then: match r.then {
                    Then::Size(v) => gb(v).into(),
                    Then::New => "New".into(),
                    Then::Small => "Under 0.5 GB".into(),
                    Then::Unknown => "\u{2013}".into(),
                },
                now: match r.now {
                    After::Size(v) => gb(v).into(),
                    After::Small => "Under 0.5 GB".into(),
                    After::Gone => "Gone".into(),
                },
                change: match r.then {
                    Then::Unknown => "\u{2013}".into(),
                    _ if r.change.abs() < 0.05 => "0 GB".into(),
                    _ => plus(r.change).into(),
                },
            });
            disk.set_rows(model(rows.collect()));
        }
        let most = (disk.get_rows().row_count() as i32 - disk.get_fit()).max(0);
        disk.set_first(disk.get_first().clamp(0, most));
        self.details();
    }

    fn choose(&self, id: &str) {
        {
            let mut s = self.s.borrow_mut();
            s.chosen = id.to_string();
            s.said = Default::default();
        }
        self.details();
    }

    fn step(&self, by: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let disk = ui.global::<Disk>();
        let rows = disk.get_rows();
        let chosen = self.s.borrow().chosen.clone();
        let Some(at) = (0..rows.row_count()).position(|i| rows.row_data(i).is_some_and(|r| r.id == chosen.as_str())) else { return };
        let to = (at as i32 + by).clamp(0, rows.row_count() as i32 - 1);
        disk.set_first(disk.get_first().clamp((to - disk.get_fit() + 1).max(0), to));
        if let Some(r) = rows.row_data(to as usize) {
            self.choose(&r.id);
        }
    }

    /// What's beside the list.
    fn details(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let (disk, s) = (ui.global::<Disk>(), self.s.borrow());
        disk.set_chosen(s.chosen.as_str().into());
        let row = s.found.iter().chain(&s.all).find(|r| id(r) == s.chosen);
        let (Some(row), Some(page)) = (row, &s.page) else {
            disk.set_name("".into());
            disk.set_part(-1);
            return;
        };
        let saved = if row.loose { None } else { page.saved_inside(&row.path, s.from.unwrap_or(0)) };
        let looked = s.looked.iter().find(|(path, ..)| *path == row.path && !row.loose);
        let looking = s.looking.as_ref().is_some_and(|(path, _)| *path == s.chosen);
        disk.set_name(row.name.as_str().into());
        disk.set_path(row.path.as_str().into());
        disk.set_place(row.place.as_str().into());
        disk.set_part(page.part_of(&row.path).map_or(-1, |n| n as i32));
        let gone = row.now == After::Gone;
        let fixture = self.fixture.borrow();
        disk.set_can_open(!gone && fixture.is_none());
        let accessible = fixture.as_ref().is_none_or(|root| Path::new(&row.path).starts_with(root));
        disk.set_can_look(!gone && accessible && !row.loose && looked.is_none());
        disk.set_looking(looking);
        let unread = looked.map_or(0, |(_, _, unread)| *unread);
        let (said, bad) = match unread {
            _ if !s.said.0.is_empty() => s.said.clone(),
            0 => Default::default(),
            1 => ("1 folder couldn't be read".into(), true),
            n => (format!("{n} folders couldn't be read"), true),
        };
        disk.set_said(said.into());
        disk.set_said_bad(bad);
        let words = match () {
            _ if looking => "",
            _ if gone => "It's been removed since then.",
            _ if row.loose && row.name == disk::LOOSE_AND_SMALL => "Files directly in this folder and subfolders too small to list.",
            _ if row.loose => "Files directly in this folder.",
            _ if looked.is_some() => "There's nothing in it.",
            _ => "The scan stopped at this folder, so it can't say what changed inside it.",
        };
        disk.set_words(words.into());
        let line = |name: &str, size: f64, change: Option<f64>| DiskInside { name: name.into(), size: gb(size).into(), change: change.filter(|c| c.abs() >= 0.1).map(plus).unwrap_or_default().into() };
        let inside = match (looked, saved) {
            (Some((_, inside, _)), _) => inside.iter().map(|(name, bytes)| line(name, *bytes as f64 / GB, None)).collect(),
            (None, Some(saved)) => saved.iter().map(|(name, size, change)| line(name, *size, *change)).collect(),
            _ => vec![],
        };
        disk.set_inside_first(0);
        disk.set_inside(model(inside));
    }

    fn say(&self, text: &str, bad: bool) {
        self.s.borrow_mut().said = (text.into(), bad);
        self.details();
    }

    fn row(&self) -> Option<Row> {
        let s = self.s.borrow();
        s.found.iter().chain(&s.all).find(|r| id(r) == s.chosen).cloned()
    }

    fn open_folder(&self) {
        if self.fixture.borrow().is_some() { return; }
        let Some(row) = self.row() else { return };
        match (self.show)(&row.path) {
            Ok(()) => self.say("", false),
            Err(why) => {
                (self.log)(&format!("FAILED disk, opening a folder: {why}"));
                self.say(&why, true)
            }
        }
    }

    fn look(&self) {
        let Some(row) = self.row() else { return };
        if let Some(root) = self.fixture.borrow().as_ref()
            && (!Path::new(&row.path).starts_with(root)
                || !std::fs::canonicalize(root).and_then(|root| std::fs::canonicalize(&row.path).map(|p| p.starts_with(root))).unwrap_or(false))
        {
            self.say("This folder is outside the fixture.", true);
            return;
        }
        let (window, path) = (self.ui.clone(), row.path.clone());
        let going = look(&row.path, move |news| {
            let path = path.clone();
            let _ = window.upgrade_in_event_loop(move |_| {
                if let Some(d) = STATE.with(|s| s.borrow().clone()) {
                    d.heard(&path, news);
                }
            });
        });
        // One at a time. Starting another stops the first.
        self.s.borrow_mut().looking = Some((row.path, going));
        self.say("Adding it up", false);
    }

    fn heard(&self, path: &str, news: Look) {
        // Ignore updates from a stopped scan or a folder the user has left.
        if !self.s.borrow().looking.as_ref().is_some_and(|(at, _)| at == path) {
            return;
        }
        let mine = self.s.borrow().chosen == path;
        match news {
            Look::Going(bytes) => {
                if mine && let Some(ui) = self.ui.upgrade() {
                    // Only the words change, so nothing else is made again.
                    let text = gb(bytes as f64 / GB) + " so far";
                    ui.global::<Disk>().set_said(text.as_str().into());
                    self.s.borrow_mut().said = (text, false);
                }
            }
            Look::Done { inside, unread } => {
                {
                    let mut s = self.s.borrow_mut();
                    s.looking = None;
                    s.looked.push((path.into(), inside, unread));
                    if mine {
                        s.said = Default::default();
                    }
                }
                self.details();
            }
            Look::Failed(why) => {
                self.s.borrow_mut().looking = None;
                (self.log)(&format!("FAILED disk, looking inside a folder: {why}"));
                if mine { self.say(&why, true) } else { self.details() }
            }
        }
    }

    /// Shows this as if a look inside had found it. For the test program's pictures.
    #[allow(dead_code)]
    pub fn found(&self, path: &str, inside: Vec<(String, u64)>, unread: usize) {
        self.s.borrow_mut().looked.push((path.into(), inside, unread));
        self.details();
    }

    fn stop(&self) {
        let was = self.s.borrow_mut().looking.take();
        if was.is_some() {
            self.say("", false);
        }
    }

    /// Beside its block, but never over another label. Counted from the bottom, because the small ones are there.
    fn label_at(&self, i: usize, tall: f32) -> f32 {
        let s = self.s.borrow();
        let Some((all, column)) = s.page.as_ref().and_then(|p| Some((holds(p), p.columns.last()?))) else { return 0.0 };
        let (mut below, mut next, mut places) = (0.0, tall + 0.5, vec![0.0; column.sizes.len()]);
        for (k, size) in column.sizes.iter().enumerate().rev() {
            let middle = tall - ((below + size / 2.0) / all) as f32 * tall - 0.5;
            next = middle.min(next - 1.0);
            places[k] = next;
            below += size;
        }
        places.get(i).copied().unwrap_or(0.0)
    }
}

/// How much the whole picture stands for: what the drive holds, or the most a scan found if Windows won't say.
fn holds(page: &Page) -> f64 {
    page.space.map_or_else(|| page.scans.iter().map(|s| s.total()).fold(1.0, f64::max), |(all, _)| all as f64 / GB)
}

fn thousands(v: f64) -> String {
    let digits = (v.round() as u64).to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Where its colour is in the theme's graph.
fn tint(t: Tint) -> i32 {
    let at = match t {
        Tint::Blue => 0,
        Tint::Green => 1,
        Tint::Violet => 2,
        Tint::Pink => 3,
        Tint::Teal => 4,
        Tint::Windows => graph::WINDOWS,
        Tint::Rest => graph::SHARED,
        Tint::Missing => graph::MISSING,
    };
    at as i32
}

fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(rows))
}
