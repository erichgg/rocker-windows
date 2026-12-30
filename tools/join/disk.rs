//! Connects the Disk tab to scan history and folder actions. The app and test program include this file.
//! It needs `crate::DeskWindow` to use ui/disk.slint.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use desk_tools::Log;
use desk_tools::disk::inside::{Look, Looking, Piece, look};
use desk_tools::disk::keep::{News, Scanner, Start, Updating};
use desk_tools::disk::{self, After, Drive, GB, Kept, Page, Row, Then, Tint, big, day::Day};
use rocker_theme::graph;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel, Weak};

use super::steady::{fill, show};
use crate::{DeskWindow, Disk, DiskBlock, DiskColumn, DiskFile, DiskInside, DiskPart, DiskRow};

thread_local! {
    static STATE: RefCell<Option<Rc<Disks>>> = const { RefCell::new(None) };
}

pub struct Disks {
    ui: Weak<DeskWindow>,
    log: Log,
    /// Opens a folder in File Explorer. A test puts its own here.
    show: Box<dyn Fn(&str) -> Result<(), String>>,
    /// Shows a file there, with it picked. A test puts its own here. Otherwise Windows is asked.
    #[allow(clippy::type_complexity)]
    pub select: RefCell<Option<Box<dyn Fn(&str) -> Result<(), String>>>>,
    /// It's sample scans, so the words say so. What the paths on the page stand for is `Page::drive`.
    sample: Cell<bool>,
    /// The drives there are to pick from, as `C:\`.
    roots: RefCell<Vec<String>>,
    reads: disk::HistoryReads,
    history_request: Cell<u64>,
    look_request: Cell<u64>,
    s: RefCell<State>,
    live: RefCell<Live>,
}

/// Where the page came from, and the program that's bringing it up to date.
#[derive(Default)]
struct Live {
    /// None for a page that was handed over, which has nothing behind it to bring up to date.
    from: Option<Source>,
    going: Option<Updating>,
    /// Files met so far.
    met: u64,
    /// Why the last try didn't finish.
    why: Option<String>,
    /// It went wrong, and didn't only give way.
    failed: bool,
    /// The page is on screen.
    open: bool,
    /// Which try is going on. News from an earlier one is let go.
    turn: u32,
    /// He pressed the button for it, so if it has to wait, it's still his when it's tried again.
    pressed: bool,
    /// Another drive's whole scan was going on when he picked this one. It finishes by itself, and this one's waits for it.
    behind: Option<(String, Updating)>,
}

#[derive(Clone)]
struct Source {
    kept: Kept,
    /// The drive that's picked, as `C:\`.
    root: String,
    scanner: Option<Scanner>,
}

#[derive(Default)]
struct State {
    page: Option<Page>,
    empty_note: Option<&'static str>,
    from: Option<usize>,
    /// Every change since that scan, both ways.
    all: Vec<Row>,
    /// The biggest folders, whether they changed or not.
    biggest: Vec<Row>,
    /// What fits the words in the search box, from the whole of the latest scan.
    found: Vec<Row>,
    chosen: String,
    /// The file that's picked, by its path.
    chosen_file: String,
    /// He picked the day to compare with, so it stays when the page is brought up to date.
    picked: bool,
    /// The look inside that's going on, and which folder it's for.
    looking: Option<(String, Looking)>,
    /// What looking inside found, until the page is opened again.
    looked: Vec<(String, Vec<Piece>, usize)>,
    /// The folders he went into from the one that's picked, one inside the other.
    within: Vec<String>,
    said: (String, bool),
}

fn id(r: &Row) -> String {
    if r.loose { r.path.clone() + "|" } else { r.path.clone() }
}

/// A folder's path after going into these from it.
fn joined(path: &str, within: &[String]) -> String {
    within.iter().fold(path.to_string(), |at, name| format!("{}\\{name}", at.trim_end_matches('\\')))
}

/// A path, and the last name in it with its slash. The page cuts the first of them short, so the name still shows.
fn in_two(path: &str) -> (&str, &str) {
    path.rfind('\\').map_or((path, ""), |at| path.split_at(at))
}

fn gb(v: f64) -> String {
    disk::in_gbs(v)
}

fn plus(v: f64) -> String {
    let sign = if v < 0.0 { '\u{2212}' } else { '+' };
    format!("{sign}{}", gb(v.abs()))
}

fn counted(n: u64, noun: &str) -> String {
    let ending = if n == 1 { "" } else { "s" };
    format!("{n} {noun}{ending}")
}

/// What was measured is the name and the size. What's only an estimate is in the tip, and is called that.
fn coverage_part(scan: &disk::scan::Scan, estimate: f64) -> DiskPart {
    let (name, size, tip) = if let Some(c) = &scan.coverage {
        let (name, size, detail) = if let Some(used) = c.used {
            let gap = disk::as_windows_says(used.abs_diff(c.counted));
            let name = if used < c.counted { "Scan exceeds used space" } else { "Unaccounted space" };
            let left = match c.unexplained() {
                Some(left) if c.own.all() > 0 && used >= c.counted => format!("\nEstimates for Windows' file table and change journal total {}, leaving about {} unexplained.", disk::as_windows_says(c.own.all()), disk::as_windows_says(left)),
                _ => String::new(),
            };
            let detail = format!("Windows says {} is used.\nThe difference is {gap}.{left}", disk::in_gb(used));
            (name, gap, detail)
        } else {
            ("Unaccounted space", "—".into(), "This scan doesn’t show how much space is in use.".into())
        };
        let mut tip = format!("Rocker counted {}. {detail}", disk::in_gb(c.counted));
        if c.denied != 0 { tip += &format!("\nWindows blocked access to {}.", counted(c.denied, "folder")); }
        if c.unverified != 0 { tip += &format!("\nRocker couldn't verify the size of {}.", counted(c.unverified, "linked file")); }
        (name, size, tip)
    } else if scan.space.is_some() {
        ("Estimated gap", gb(estimate), "Older scan. This estimate uses rounded sizes.".into())
    } else {
        ("Unaccounted space", "—".into(), "This scan doesn’t show how much space is in use.".into())
    };
    DiskPart { name: name.into(), size: size.into(), tint: tint(Tint::Missing), tip: tip.into() }
}

/// Wire the page. Nothing is read until `open`.
pub fn connect(ui: &DeskWindow, log: Log, show: impl Fn(&str) -> Result<(), String> + 'static) -> Rc<Disks> {
    let d = Rc::new(Disks { ui: ui.as_weak(), log, show: Box::new(show), select: Default::default(), sample: Default::default(), roots: Default::default(), reads: Default::default(), history_request: Cell::new(0), look_request: Cell::new(0), s: Default::default(), live: Default::default() });
    STATE.with(|s| *s.borrow_mut() = Some(d.clone()));
    let disk = ui.global::<Disk>();
    macro_rules! on {
        ($set:ident, |$d:ident $(, $arg:ident)*| $body:expr) => {{
            let $d = d.clone();
            disk.$set(move |$($arg),*| $body);
        }};
    }
    on!(on_from_picked, |d, n| d.pick_day(n as usize));
    on!(on_way_picked, |d, shrank| d.way(shrank));
    on!(on_biggest_picked, |d| d.biggest());
    on!(on_files_picked, |d| d.files(false));
    on!(on_unread_picked, |d| d.files(true));
    on!(on_scan, |d| d.update(Start::Pressed));
    on!(on_scan_stop, |d| d.stop_scan());
    on!(on_drive_picked, |d, n| d.pick_drive(n as usize));
    on!(on_find_changed, |d, _text| d.typed());
    on!(on_choose, |d, id| d.choose(&id));
    on!(on_step, |d, by| d.step(by));
    on!(on_open_folder, |d| d.open_folder());
    on!(on_look, |d| d.look());
    on!(on_stop, |d| d.stop());
    on!(on_go_in, |d, name| d.go_in(&name));
    on!(on_go_up, |d| d.go_up());
    // Break opportunities are display-only. Explorer and screen readers get the actual path.
    disk.on_break_path(|path| path.as_str().replace('\\', "\\\u{200b}").into());
    disk.on_front(|path| in_two(&path).0.into());
    disk.on_back(|path| in_two(&path).1.into());
    d
}

impl Disks {
    /// Fetch drives and history away from the window. Switching tabs invalidates older replies.
    pub fn open(&self, kept: &Kept) {
        self.open_with(kept, Scanner::here());
    }

    fn next_read(&self) -> u64 {
        let request = self.history_request.get().wrapping_add(1);
        self.history_request.set(request);
        request
    }

    pub fn delayed_fixture(self: &Rc<Self>, folder: std::path::PathBuf, fail: bool) {
        // A scan that was already running finishes before the first history
        // read returns. Its replacement must keep the original wait alive.
        self.begin_read(false);
        let request = self.begin_read(true);
        let disks = self.clone();
        slint::Timer::single_shot(std::time::Duration::from_secs(3), move || {
            if disks.history_request.get() != request { return; }
            if fail {
                disks.opened(Err(std::io::ErrorKind::PermissionDenied.into()), || None, None, false);
            } else {
                disks.open_fixture(&folder);
            }
        });
    }

    fn reading(&self, yes: bool) {
        if let Some(ui) = self.ui.upgrade() { ui.global::<Disk>().set_reading(yes); }
    }

    pub fn open_with(&self, kept: &Kept, scanner: Option<Scanner>) {
        self.reading(true);
        self.sample.set(false);
        self.live.borrow_mut().open = false;
        let request = self.next_read();
        if kept.drive != Drive::This {
            return self.drives(kept, scanner, kept.drive.roots());
        }
        let (kept, window) = (kept.clone(), self.ui.clone());
        self.reads.replace(move || {
            let roots = kept.drive.roots();
            let _ = show(&window, move |_| {
                if let Some(d) = STATE.with(|s| s.borrow().clone()) && d.history_request.get() == request {
                    d.drives(&kept, scanner, roots);
                }
            });
        });
    }

    fn drives(&self, kept: &Kept, scanner: Option<Scanner>, roots: Vec<String>) {
        {
            let mut live = self.live.borrow_mut();
            // The drive he had last, if it's still there.
            let last = live.from.take().map(|f| f.root);
            let there = last.clone().filter(|root| roots.contains(root)).or_else(|| roots.iter().find(|r| *r == disk::C).or(roots.first()).cloned());
            let root = there.unwrap_or(disk::C.into());
            if last.is_some_and(|last| last != root) {
                live.let_go();
            }
            live.from = Some(Source { kept: kept.clone(), root, scanner });
            live.open = true;
            if live.going.is_none() {
                (live.why, live.failed) = (None, false);
            }
        }
        *self.roots.borrow_mut() = roots;
        self.show_drives();
        self.read(false);
    }

    /// The drives, when there's more than one.
    fn show_drives(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let (disk, roots, root) = (ui.global::<Disk>(), self.roots.borrow(), self.root());
        disk.set_drive(roots.iter().position(|r| *r == root).map_or(-1, |at| at as i32));
        let drives: Vec<SharedString> = if roots.len() > 1 { roots.iter().map(|r| r.trim_end_matches('\\').into()).collect() } else { vec![] };
        // The same ones stay as they are, so the one he pressed keeps the keyboard.
        if disk.get_drives().iter().ne(drives.iter().cloned()) {
            fill(disk.get_drives(), drives, |m| disk.set_drives(m));
        }
    }

    /// Another drive, with its own scans.
    fn pick_drive(&self, n: usize) {
        let Some(root) = self.roots.borrow().get(n).cloned() else { return };
        if root == self.root() {
            return;
        }
        {
            let mut live = self.live.borrow_mut();
            live.let_go();
            let Some(from) = &mut live.from else { return };
            from.root = root;
        }
        self.stop();
        self.show_drives();
        self.read(false);
    }

    /// The drive the page is about.
    fn root(&self) -> String {
        self.live.borrow().from.as_ref().map_or(disk::C.into(), |f| f.root.clone())
    }

    /// One that nobody pressed a button for. He's waiting for the first one all the same, and for one that finds the
    /// biggest files.
    fn by_itself(&self) -> Start {
        if self.s.borrow().page.as_ref().is_none_or(|p| p.scans.is_empty() || p.big.is_none()) { Start::First } else { Start::Behind }
    }

    fn begin_read(&self, again: bool) -> u64 {
        // A scan can finish before the first read. Keep that wait, or the
        // headline and figures if they're already here, until opened().
        if !again { self.reading(true); }
        self.next_read()
    }

    /// `again` when it's the same page with newer figures in it, so it stays where he left it.
    fn read(&self, again: bool) {
        let Some(from) = self.live.borrow().from.clone() else { return };
        let request = self.begin_read(again);
        if from.kept.drive != Drive::This {
            self.loaded(disk::open_on(&from.kept, &from.root), None, again);
            return;
        }
        // Never leave a previous drive's actions enabled under the new drive's heading.
        if self.s.borrow().page.as_ref().is_some_and(|page| page.root != from.root) {
            let mut blank = Page::new(vec![], vec![], None, Day::today());
            blank.root = from.root.clone();
            self.fill_history(blank, Some("Reading saved scans."), false);
        }
        let window = self.ui.clone();
        self.reads.replace(move || {
            let result = disk::open_on(&from.kept, &from.root);
            let fallback = if result.is_err() { disk::space_on(&from.root) } else { None };
            let _ = show(&window, move |_| {
                if let Some(d) = STATE.with(|s| s.borrow().clone()) && d.history_request.get() == request {
                    d.loaded(result, fallback, again);
                }
            });
        });
    }

    fn loaded(&self, result: std::io::Result<Page>, fallback: Option<(u64, u64)>, again: bool) {
        self.opened(result, || fallback, None, again);
        if !again { self.update(self.by_itself()); }
    }

    pub fn finish(&self) {
        self.leave();
        *self.live.borrow_mut() = Live::default();
    }

    pub fn open_fixture(&self, folder: &Path) {
        self.next_read();
        self.sample.set(true);
        *self.live.borrow_mut() = Live::default();
        self.roots.borrow_mut().clear();
        self.show_drives();
        self.opened(disk::open_sample(folder), || None, Some("No sample scans are available."), false);
    }

    fn opened(&self, result: std::io::Result<Page>, fallback_space: impl FnOnce() -> Option<(u64, u64)>, empty_note: Option<&'static str>, again: bool) {
        self.reading(false);
        match result {
            Ok(page) => {
                if !page.damaged.is_empty() {
                    (self.log)(&format!("FAILED disk: {} of the saved scans can't be read", page.damaged.len()));
                }
                if let Some((words, why)) = &page.trouble {
                    (self.log)(&format!("FAILED disk: {words} {why}"));
                }
                self.fill_history(page, empty_note, again);
            }
            Err(e) => {
                (self.log)(&format!("FAILED disk: the saved scans can't be read: {e}"));
                let page = Page { root: self.root(), ..Page::new(vec![], vec![], fallback_space(), Day::today()) };
                self.fill_history(page, Some("The saved scans can't be read. The log says why."), again);
            }
        }
    }

    /// Starts a scan in a program of its own, unless one is going on.
    fn update(&self, start: Start) {
        let mut live = self.live.borrow_mut();
        if live.going.is_some() {
            return;
        }
        let Some(Source { kept, root, scanner: Some(scanner), .. }) = live.from.clone() else { return };
        live.turn += 1;
        (live.met, live.why, live.failed, live.pressed) = (0, None, false, start == Start::Pressed);
        let (window, turn) = (self.ui.clone(), live.turn);
        let begun = Updating::begin(&scanner, &kept.own, &root, start, move |news| {
            let _ = show(&window, move |_| {
                if let Some(d) = STATE.with(|s| s.borrow().clone()) {
                    d.scanned(turn, news);
                }
            });
        });
        match begun {
            Ok(going) => live.going = Some(going),
            Err(e) => {
                (self.log)(&format!("FAILED disk: the scan didn't start: {e}"));
                (live.why, live.failed) = (Some("The scan didn't start. The log says why.".into()), true);
            }
        }
        drop(live);
        self.scan_words();
    }

    fn scanned(&self, turn: u32, news: News) {
        {
            let mut live = self.live.borrow_mut();
            if live.turn != turn || live.going.is_none() {
                return;
            }
            if let News::Files(n) = news {
                live.met = n;
            } else {
                (live.going, live.behind) = (None, None);
            }
            match &news {
                News::Failed(why) => {
                    (self.log)(&format!("FAILED disk: {why}"));
                    (live.why, live.failed) = (Some(why.clone()), true);
                }
                News::Later(first) => {
                    live.why = Some(first.clone());
                    // It looks again in a minute, for as long as the page is open.
                    slint::Timer::single_shot(std::time::Duration::from_secs(60), move || {
                        if let Some(d) = STATE.with(|s| s.borrow().clone()) {
                            d.look_again(turn);
                        }
                    });
                }
                _ => {}
            }
        }
        if self.live.borrow().open {
            if news == News::Done { self.read(true) } else { self.scan_words() }
        }
    }

    fn look_again(&self, turn: u32) {
        let (waiting, pressed) = {
            let live = self.live.borrow();
            (live.open && live.turn == turn && live.going.is_none(), live.pressed)
        };
        if waiting {
            self.update(if pressed { Start::Pressed } else { self.by_itself() });
        }
    }

    fn stop_scan(&self) {
        // This one may only be waiting for the drive he was on before. Then that's the scan he's stopping.
        let (going, behind) = {
            let mut live = self.live.borrow_mut();
            (live.going.take(), live.behind.take())
        };
        going.into_iter().chain(behind.map(|(_, scan)| scan)).for_each(Updating::stop);
        self.scan_words();
    }

    /// What the page says about scanning: in the list when there's nothing else to show there, by the date, and on the
    /// button, which is there whatever he's looking at.
    fn scan_words(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let (disk, s, live) = (ui.global::<Disk>(), self.s.borrow(), self.live.borrow());
        let Some(page) = &s.page else { return };
        let (going, can) = (live.going.is_some(), live.from.as_ref().is_some_and(|f| f.scanner.is_some()));
        let nothing = page.scans.is_empty() && page.damaged.is_empty() && s.empty_note.is_none();
        let wanted = can && (nothing || page.scans.is_empty() || disk.get_files() && page.big.is_none());
        let words = match &live.why {
            _ if !wanted => String::new(),
            _ if going && live.met > 0 => format!("Scanning {}, {} files so far.", page.letter(), thousands(live.met as f64)),
            _ if going && live.behind.is_some() => format!("Waiting for the scan of {} to finish.", live.behind.as_ref().map_or("", |(drive, _)| drive.as_str())),
            _ if going => format!("Scanning {}.", page.letter()),
            Some(why) => why.clone(),
            None if nothing => not_yet(page),
            None => disk.get_none().into(),
        };
        disk.set_scan_words(words.into());
        disk.set_scanning(going);
        disk.set_can_scan(can);
        // He asked for it, or it went wrong. One that started by itself and has to wait is nothing to tell him of.
        let told = live.why.as_deref().filter(|_| !going && (live.failed || live.pressed));
        disk.set_scan_tip(told.unwrap_or_default().into());
        let when = match page.when() {
            when if page.scans.is_empty() => when,
            when if going => format!("Updating. {when}"),
            when if live.failed => format!("Scan failed. {when}"),
            when if told.is_some() => format!("Waiting. {when}"),
            when => when,
        };
        disk.set_when(when.into());
    }

    /// The page went away, so nothing goes on.
    pub fn leave(&self) {
        self.reading(false);
        self.next_read();
        self.reads.cancel();
        self.live.borrow_mut().open = false;
        self.stop();
    }

    #[allow(dead_code)] // The tools walkthrough supplies pages directly.
    pub fn fill(&self, page: Page) {
        *self.live.borrow_mut() = Live::default();
        self.fill_history(page, None, false);
    }

    pub(crate) fn fill_history(&self, page: Page, empty_note: Option<&'static str>, again: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        let disk = ui.global::<Disk>();
        let all = holds(&page);
        let before = if page.space.is_some() { "Capacity" } else { "Peak" };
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
        fill(disk.get_columns(), columns.collect(), |m| disk.set_columns(m));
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
        fill(disk.get_parts(), parts.collect(), |m| disk.set_parts(m));
        let damaged = match page.damaged.as_slice() {
            [] => None,
            [one] => Some(format!("The scan from {} is damaged.", one.text(page.today))),
            more => Some(format!("{} scans are damaged.", more.len())),
        };
        let trouble = page.trouble.as_ref().map(|(words, _)| words.to_string());
        disk.set_wrong(trouble.into_iter().chain(damaged).collect::<Vec<_>>().join(" ").into());
        disk.set_files_by(page.big.iter().flatten().map(|f| f.bytes).reduce(|a, b| a + b).map(disk::in_gb).unwrap_or_default().into());
        disk.set_unread_by(if page.unread().is_empty() { "".into() } else { thousands(page.unread().len() as f64).into() });
        let mut from = page.before();
        self.look_request.set(self.look_request.get().wrapping_add(1));
        // The first scan came in while he was waiting for it on the tab the page opens on.
        let mut start = !again;
        {
            let mut s = self.s.borrow_mut();
            let was = std::mem::take(&mut *s);
            if again {
                let nothing = was.page.as_ref().is_none_or(|p| p.scans.is_empty());
                start = nothing && !disk.get_files() && !disk.get_biggest() && !disk.get_shrank() && disk.get_find().is_empty();
                // Keep navigation, but a new scan invalidates folder contents and pending looks.
                let day = was.from.filter(|_| was.picked).and_then(|i| Some(was.page.as_ref()?.scans.get(i)?.day));
                let same = day.and_then(|day| page.scans.iter().position(|s| s.day == day)).filter(|i| i + 1 < page.scans.len());
                from = same.or(from);
                *s = State { picked: same.is_some(), chosen: was.chosen, chosen_file: was.chosen_file, within: was.within, ..Default::default() };
            }
            (s.page, s.empty_note) = (Some(page), empty_note);
        }
        if !again {
            disk.set_find("".into());
            disk.set_narrowed(false);
            disk.set_shrank(false);
            disk.set_biggest(false);
            disk.set_files(false);
            disk.set_unread(false);
            disk.set_first(0);
        } else if disk.get_unread() && page_reads_all(&self.s.borrow()) {
            // The tab he was on has gone, because everything was read this time.
            disk.set_files(false);
            disk.set_unread(false);
        }
        self.changes(from);
        if start {
            self.start(&disk);
        }
        self.list();
    }

    /// The tab the page opens on: what grew, or when that's empty, as it is after the first scan, the first one that has
    /// something in it.
    fn start(&self, disk: &Disk) {
        let s = self.s.borrow();
        let grew = s.all.iter().any(|r| r.change > 0.0);
        let folders = !grew && !s.biggest.is_empty();
        let files = !grew && !folders && s.page.as_ref().is_some_and(|p| p.big.as_ref().is_some_and(|b| !b.is_empty()));
        disk.set_biggest(folders);
        disk.set_files(files);
    }

    fn changes(&self, from: Option<usize>) {
        let mut s = self.s.borrow_mut();
        s.all = s.page.as_ref().zip(from).map(|(page, from)| page.changes(from)).unwrap_or_default();
        s.biggest = s.page.as_ref().map(|page| page.biggest(from)).unwrap_or_default();
        s.from = from;
        // The totals on the tabs go with the comparison, whichever tab he's on.
        let known = s.page.as_ref().zip(from).is_some_and(|(page, from)| !page.different_measurement(from));
        let sum = |grew: bool| {
            let this_way = || s.all.iter().filter(|r| (r.change > 0.0) == grew);
            match this_way().filter(|r| !r.unsure).map(|r| r.change).sum::<f64>() {
                _ if !known => String::new(),
                // There's something, and it can't be said how much.
                0.0 if this_way().next().is_some() => String::new(),
                0.0 => "0 GB".into(),
                v => plus(v),
            }
        };
        if let Some(ui) = self.ui.upgrade() {
            let disk = ui.global::<Disk>();
            disk.set_grew_by(sum(true).into());
            disk.set_shrank_by(sum(false).into());
            let take: f64 = s.biggest.iter().map(size_now).sum();
            disk.set_biggest_by(if s.biggest.is_empty() { "".into() } else { gb(take).into() });
        }
    }

    /// A day in the picture. The folders are compared with it, whichever list of them he's on. From the files it goes to what
    /// grew since then.
    fn pick_day(&self, from: usize) {
        if let Some(ui) = self.ui.upgrade()
            && ui.global::<Disk>().get_files()
        {
            self.turn_to(false, false, false);
        }
        self.s.borrow_mut().picked = true;
        self.compare(from);
    }

    /// The biggest files, or the folders that couldn't be read.
    fn files(&self, unread: bool) {
        self.turn_to(false, true, unread);
        self.first();
        self.list();
    }

    /// The biggest folders.
    fn biggest(&self) {
        self.turn_to(true, false, false);
        self.s.borrow_mut().chosen.clear();
        self.first();
        self.list();
    }

    /// To the biggest folders or files, or back to what grew and shrank. What was typed stays, and looks through this list.
    fn turn_to(&self, biggest: bool, files: bool, unread: bool) {
        let Some(ui) = self.ui.upgrade() else { return };
        let disk = ui.global::<Disk>();
        if (disk.get_biggest(), disk.get_files(), disk.get_unread()) != (biggest, files, unread) {
            disk.set_biggest(biggest);
            disk.set_files(files);
            disk.set_unread(unread);
            self.s.borrow_mut().said = Default::default();
        }
        // Typed there, a search looks through both of them. Pressing one of them, it's only for that one.
        disk.set_narrowed(!biggest && !files && !disk.get_find().trim().is_empty());
    }

    fn compare(&self, from: usize) {
        self.changes(Some(from));
        self.s.borrow_mut().chosen.clear();
        self.first();
        self.list();
    }

    fn way(&self, shrank: bool) {
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Disk>().set_shrank(shrank);
        }
        self.turn_to(false, false, false);
        self.s.borrow_mut().chosen.clear();
        self.first();
        self.list();
    }

    /// Other words are another list, so it starts from the top with the first of them picked.
    fn typed(&self) {
        if let Some(ui) = self.ui.upgrade()
            && ui.global::<Disk>().get_find().trim().is_empty()
        {
            ui.global::<Disk>().set_narrowed(false);
        }
        {
            let mut s = self.s.borrow_mut();
            s.chosen.clear();
            s.chosen_file.clear();
        }
        self.first();
        self.list();
    }

    fn first(&self) {
        self.s.borrow_mut().within.clear();
        if let Some(ui) = self.ui.upgrade() {
            ui.global::<Disk>().set_first(0);
        }
    }

    /// The rows for what's picked and typed, and the sentence that goes with them.
    fn list(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let disk = ui.global::<Disk>();
        if disk.get_files() {
            return if disk.get_unread() { self.list_unread(&ui) } else { self.list_files(&ui) };
        }
        {
            let mut s = self.s.borrow_mut();
            let State { page: Some(page), empty_note, from, all, biggest, found, chosen, within, said, .. } = &mut *s else { return };
            let sample = self.sample.get();
            let (shrank, most, typed) = (disk.get_shrank(), disk.get_biggest(), disk.get_find());
            let finding = !typed.trim().is_empty();
            let narrowed = finding && !most && disk.get_narrowed();
            let different = from.is_some_and(|f| page.different_measurement(f));
            let known = from.is_some() && !different;
            disk.set_sentence(if most { page.folders_sentence(sample, biggest) }
                else if sample { page.sample_sentence(*from, !shrank, all) }
                else { page.sentence(*from, !shrank, all) }.into());
            let mut metrics = page.chart_metrics(sample);
            if most && !biggest.is_empty() {
                let total = biggest.iter().map(|r| if let After::Size(gb) = r.now { gb } else { 0. }).sum();
                metrics += &format!("   ·   Top {}  {}", biggest.len(), disk::in_gbs(total));
            } else if !most && different {
                metrics += "   ·   Different scan methods";
            } else if !most && known {
                let mut relevant = all.iter().filter(|r| (r.change > 0.0) != shrank).peekable();
                if relevant.peek().is_some() && relevant.all(|r| r.unsure) {
                    metrics += "   ·   Incomplete comparison";
                }
            }
            disk.set_chart_summary(metrics.into());
            disk.set_from(from.map_or(-1, |f| f as i32));
            *found = page.find(&typed, *from, all);
            let rows: Vec<&Row> = if finding && most { found.iter().filter(|r| !r.loose && matches!(r.now, After::Size(_))).collect() }
                else if narrowed { all.iter().filter(|r| (r.change < 0.0) == shrank && found.iter().any(|f| id(f) == id(r))).collect() }
                else if finding { found.iter().collect() }
                else if most { biggest.iter().collect() }
                else { all.iter().filter(|r| (r.change < 0.0) == shrank).collect() };
            if !rows.iter().any(|r| id(r) == *chosen) {
                *chosen = rows.first().map(|r| id(r)).unwrap_or_default();
                within.clear();
                // What was said was about the one before.
                *said = Default::default();
            }
            let count = match rows.len() {
                _ if page.scans.is_empty() || !known && !finding && !most => String::new(),
                1 => "1 folder".into(),
                n => format!("{n} folders"),
            };
            disk.set_count(count.into());
            let since = if finding && !narrowed || most { "compared with" } else { "since" };
            let day = from.filter(|_| known || !finding && !most).map(|f| format!("{since} {}", page.scans[f].day.text(page.today)));
            disk.set_since(day.unwrap_or(if most && !rows.is_empty() { "biggest first" } else { "" }.into()).into());
            disk.set_none(if narrowed && known {
                format!("Nothing called \"{}\" {} by half a GB.", typed.trim(), if shrank { "shrank" } else { "grew" }).into()
            } else if finding && !narrowed && !page.scans.is_empty() {
                format!("No folder called \"{}\" is listed in the last scan. It skips small ones.", typed.trim()).into()
            } else if most && !page.scans.is_empty() {
                "The scan found no folder over half a GB.".into()
            } else if different {
                "Changes need two scans measured the same way. Rocker now counts space on disk.".into()
            } else { match page.scans.len() {
                0 if !page.damaged.is_empty() => "No readable scans. Check the files or restore a copy.".into(),
                0 => empty_note.map_or_else(|| not_yet(page), Into::into).into(),
                // Another one today takes this one's place.
                1 => "This shows what changed once there's a scan from another day.".into(),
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
                    Then::Unread => "Not read".into(),
                    Then::Unknown => "\u{2013}".into(),
                },
                now: match r.now {
                    After::Size(v) => gb(v).into(),
                    After::Small => "Under 0.5 GB".into(),
                    After::Gone => "Gone".into(),
                    After::Unread => "Not read".into(),
                },
                change: match r.then {
                    Then::Unknown => "\u{2013}".into(),
                    _ if r.unsure => "Unknown".into(),
                    _ if r.change.abs() < 0.05 => "0 GB".into(),
                    _ => plus(r.change).into(),
                },
            });
            fill(disk.get_rows(), rows.collect(), |m| disk.set_rows(m));
        }
        self.listed(&disk, disk.get_rows().row_count());
    }

    /// The biggest files that fit what's typed.
    fn list_files(&self, ui: &DeskWindow) {
        let disk = ui.global::<Disk>();
        let count = {
            let mut s = self.s.borrow_mut();
            let State { page: Some(page), empty_note, chosen_file, said, .. } = &mut *s else { return };
            let typed = disk.get_find();
            let find = typed.trim().to_lowercase();
            let files: Vec<&big::File> = page.big.iter().flatten().filter(|f| find.is_empty() || f.path.to_lowercase().contains(&find)).collect();
            if !files.iter().any(|f| f.path == *chosen_file) {
                *chosen_file = files.first().map(|f| f.path.clone()).unwrap_or_default();
                // What was said was about the one before.
                *said = Default::default();
            }
            disk.set_sentence(page.files_sentence(self.sample.get()).into());
            let mut metrics = page.chart_metrics(self.sample.get());
            if let Some(files) = page.big.as_ref().filter(|v| !v.is_empty()) {
                let total = files.iter().map(|file| file.bytes).sum();
                metrics += &format!("   ·   Top {}  {}", files.len(), disk::in_gb(total));
            }
            disk.set_chart_summary(metrics.into());
            // Nothing here is since a day.
            disk.set_from(-1);
            disk.set_since(if page.big.is_some() { "biggest first" } else { "" }.into());
            disk.set_count(match files.len() {
                0 => "".into(),
                1 => "1 file".into(),
                n => format!("{n} files").into(),
            });
            disk.set_none(match &page.big {
                _ if page.scans.is_empty() => empty_note.map_or_else(|| not_yet(page), Into::into).into(),
                None => "The biggest files show here after the next scan.".into(),
                Some(_) if !find.is_empty() => format!("No file here is called \"{typed}\".").into(),
                Some(_) => "The scan found no files.".into(),
            });
            let rows = files.iter().map(|f| DiskFile {
                id: f.path.as_str().into(),
                name: name_of(&f.path).into(),
                place: disk::place(&f.path).into(),
                size: disk::in_gb(f.bytes).into(),
                changed: Day::of_seconds(f.touched).map(|day| day.text(page.today)).unwrap_or_default().into(),
            });
            fill(disk.get_file_rows(), rows.collect(), |m| disk.set_file_rows(m));
            files.len()
        };
        self.listed(&disk, count);
    }

    /// Each folder that couldn't be read, by name.
    fn list_unread(&self, ui: &DeskWindow) {
        let disk = ui.global::<Disk>();
        let count = {
            let mut s = self.s.borrow_mut();
            let State { page: Some(page), chosen_file, .. } = &mut *s else { return };
            let typed = disk.get_find();
            let find = typed.trim().to_lowercase();
            let folders: Vec<&String> = page.unread().iter().map(|u| &u.path).filter(|p| find.is_empty() || p.to_lowercase().contains(&find)).collect();
            if !folders.iter().any(|p| *p == chosen_file) {
                *chosen_file = folders.first().map(|p| p.to_string()).unwrap_or_default();
            }
            let sentence = if self.sample.get() { page.sample_sentence(None, true, &[]) } else { page.sentence(None, true, &[]) };
            // The true figure, whatever it's made of. The legend says what's known about it.
            let missing = page.latest().and_then(|s| s.coverage.as_ref()?.missing());
            let mut metrics = page.chart_metrics(self.sample.get());
            if let Some(n) = missing.filter(|n| *n > 0) {
                metrics += &format!("   ·   Uncounted  {}", disk::as_windows_says(n));
            }
            disk.set_chart_summary(metrics.into());
            disk.set_sentence(match missing {
                Some(missing) if missing > 0 => format!("{sentence} {} isn't counted.", disk::as_windows_says(missing)),
                _ => sentence,
            }.into());
            disk.set_from(-1);
            disk.set_since("couldn't be read".into());
            disk.set_count(match folders.len() {
                0 => "".into(),
                1 => "1 folder".into(),
                n => format!("{} folders", thousands(n as f64)).into(),
            });
            disk.set_none(format!("No folder here is called \"{typed}\".").into());
            let rows = folders.iter().map(|p| DiskFile { id: p.as_str().into(), name: name_of(p).into(), place: disk::place(p).into(), ..Default::default() });
            fill(disk.get_file_rows(), rows.collect(), |m| disk.set_file_rows(m));
            folders.len()
        };
        self.listed(&disk, count);
    }

    /// The list has this many rows now.
    fn listed(&self, disk: &Disk, count: usize) {
        disk.set_first(disk.get_first().clamp(0, (count as i32 - disk.get_fit()).max(0)));
        self.scan_words();
        self.details();
    }

    fn choose(&self, id: &str) {
        {
            let mut s = self.s.borrow_mut();
            let files = self.ui.upgrade().is_some_and(|ui| ui.global::<Disk>().get_files());
            *(if files { &mut s.chosen_file } else { &mut s.chosen }) = id.to_string();
            if !files { s.within.clear(); }
            s.said = Default::default();
        }
        self.details();
    }

    fn step(&self, by: i32) {
        let Some(ui) = self.ui.upgrade() else { return };
        let disk = ui.global::<Disk>();
        let (rows, files) = (disk.get_rows(), disk.get_file_rows());
        let (count, id) = if disk.get_files() {
            (files.row_count(), Box::new(|i| files.row_data(i).map(|f| f.id)) as Box<dyn Fn(usize) -> Option<SharedString>>)
        } else {
            (rows.row_count(), Box::new(|i| rows.row_data(i).map(|r| r.id)) as _)
        };
        let chosen = disk.get_chosen();
        let Some(at) = (0..count).position(|i| id(i).is_some_and(|id| id == chosen)) else { return };
        let to = (at as i32 + by).clamp(0, count as i32 - 1);
        disk.set_first(disk.get_first().clamp((to - disk.get_fit() + 1).max(0), to));
        if let Some(id) = id(to as usize) {
            self.choose(&id);
        }
    }

    /// What's beside the list.
    fn details(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let (disk, s) = (ui.global::<Disk>(), self.s.borrow());
        if disk.get_files() {
            return self.file_details(&disk, &s);
        }
        disk.set_chosen(s.chosen.as_str().into());
        let row = s.rows().find(|r| id(r) == s.chosen);
        let (Some(row), Some(page)) = (row, &s.page) else {
            disk.set_name("".into());
            disk.set_above("".into());
            disk.set_part(-1);
            return;
        };
        // The folder that's picked, or the one he went into from there.
        let path = joined(&row.path, &s.within);
        let deeper = !s.within.is_empty();
        let saved = if row.loose { None } else { page.saved_inside(&path, s.from.unwrap_or(0)) };
        let looked = s.looked.iter().find(|(at, ..)| *at == path && !row.loose);
        let looking = !row.loose && s.looking.as_ref().is_some_and(|(at, _)| *at == path);
        let above = s.within.split_last().map(|(_, rest)| joined(&row.path, rest)).unwrap_or_default();
        disk.set_name(s.within.last().unwrap_or(&row.name).as_str().into());
        disk.set_path(path.as_str().into());
        disk.set_place(if deeper { above.as_str().into() } else { row.place.as_str().into() });
        disk.set_above(name_of(&above).into());
        disk.set_part(page.part_of(&path).map_or(-1, |n| n as i32));
        let gone = !deeper && row.now == After::Gone;
        disk.set_can_open(!gone && !self.sample.get());
        disk.set_can_look(!gone && page.drive != Drive::None && !row.loose && looked.is_none());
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
            _ if row.unsure && !deeper && (row.then == Then::Small || row.now == After::Small || row.loose) =>
                "One scan grouped small folders together, so the exact change is unknown.",
            _ if row.unsure && !deeper => "Only one of the two scans could read all of this, so how much it changed isn't known.",
            _ if row.loose && row.name == disk::LOOSE_AND_SMALL => "Files directly in this folder and subfolders too small to list.",
            _ if row.loose => "Files directly in this folder.",
            _ if looked.is_some() => "There's nothing in it.",
            _ if disk.get_biggest() && disk.get_can_look() => "Look inside adds up what's in it.",
            _ if disk.get_can_look() => "The scan doesn't say what changed inside it. Look inside adds up what's in it now.",
            _ => "The scan doesn't say what's inside it.",
        };
        disk.set_words(words.into());
        // Only while there's a drive to look on.
        let there = !gone && page.drive != Drive::None;
        let most = match (looked, &saved) {
            (Some((_, inside, _)), _) => inside.iter().map(|p| p.bytes as f64 / GB).fold(0.0, f64::max),
            (None, Some(saved)) => saved.iter().map(|(_, size, _)| *size).fold(0.0, f64::max),
            _ => 0.0,
        };
        let share = |size: f64| if most > 0.0 { (size / most) as f32 } else { 0.0 };
        let line = |name: &str, folder: bool, size: f64, change: Option<f64>| DiskInside { name: name.into(), share: share(size), folder: folder && there, size: gb(size).into(), change: change.filter(|c| c.abs() >= 0.1).map(plus).unwrap_or_default().into() };
        let inside = match (looked, saved) {
            (Some((_, inside, _)), _) => inside.iter().map(|p| line(&p.name, p.folder, p.bytes as f64 / GB, None)).collect(),
            (None, Some(saved)) => saved.iter().map(|(name, size, change)| line(name, true, *size, *change)).collect(),
            _ => vec![],
        };
        disk.set_inside_first(0);
        fill(disk.get_inside(), inside, |m| disk.set_inside(m));
    }

    fn file_details(&self, disk: &Disk, s: &State) {
        disk.set_chosen(s.chosen_file.as_str().into());
        disk.set_above("".into());
        if disk.get_unread() {
            disk.set_name(name_of(&s.chosen_file).into());
            disk.set_path(s.chosen_file.as_str().into());
            disk.set_place("".into());
            disk.set_part(-1);
            // Opening it in File Explorer would offer to change who may read it, so there's no button for that.
            disk.set_can_open(false);
            disk.set_can_look(false);
            disk.set_looking(false);
            disk.set_said("".into());
            disk.set_words(if disk::scan::key(&s.chosen_file).ends_with(r":\system volume information") {
                "Windows keeps restore points in here, and doesn't let your account see how much they take. It isn't counted."
            } else {
                "Rocker couldn't list everything in this folder. Accessible items may still be counted."
            }.into());
            return disk.set_inside(model(vec![]));
        }
        let Some((file, page)) = s.page.as_ref().and_then(|p| Some((p.big.iter().flatten().find(|f| f.path == s.chosen_file)?, p))) else {
            disk.set_name("".into());
            disk.set_part(-1);
            return;
        };
        disk.set_name(name_of(&file.path).into());
        disk.set_path(file.path.as_str().into());
        disk.set_place("".into());
        // At the top of the drive, the folder is the drive.
        disk.set_folder(match file.path.rsplit_once('\\') {
            Some((drive, _)) if drive.len() == 2 => format!("{drive}\\").into(),
            folder => folder.map_or("", |(folder, _)| folder).into(),
        });
        disk.set_changed(Day::moment(file.touched).map_or("Windows doesn't say".into(), |(day, at)| format!("{} at {at}", day.text(page.today))).into());
        let size = disk::in_gb(file.bytes);
        disk.set_size(page.share(file.bytes).map_or(size.clone(), |share| format!("{size}, {share}")).into());
        disk.set_part(page.part_of(&file.path).map_or(-1, |n| n as i32));
        disk.set_can_open(true);
        disk.set_can_look(false);
        disk.set_looking(false);
        disk.set_said(s.said.0.as_str().into());
        disk.set_said_bad(s.said.1);
        disk.set_words(of_windows(&file.path).into());
        disk.set_inside(model(vec![]));
    }

    /// Asks File Explorer to show the file that's picked.
    fn show_file(&self) {
        let path = self.s.borrow().chosen_file.clone();
        if path.is_empty() {
            return;
        }
        if let Some(select) = &*self.select.borrow() {
            return self.shown(&path, select(&path));
        }
        // The path is only what the page calls it, unless it's this PC's own drive.
        if self.drive() != Drive::This {
            return self.shown(&path, Err("File Explorer is outside this fixture.".into()));
        }
        let (window, of) = (self.ui.clone(), path.clone());
        disk::select(&path, move |went| {
            let _ = show(&window, move |_| {
                if let Some(d) = STATE.with(|s| s.borrow().clone()) {
                    d.shown(&of, went);
                }
            });
        });
    }

    fn shown(&self, path: &str, went: Result<(), String>) {
        if let Err(why) = &went {
            (self.log)(&format!("FAILED disk, showing a file: {why}"));
        }
        // He may have picked another one since.
        let here = self.ui.upgrade().is_some_and(|ui| ui.global::<Disk>().get_files());
        if here && self.s.borrow().chosen_file == path {
            let why = went.err().unwrap_or_default();
            self.say(&why, !why.is_empty());
        }
    }

    fn say(&self, text: &str, bad: bool) {
        self.s.borrow_mut().said = (text.into(), bad);
        self.details();
    }

    fn drive(&self) -> Drive {
        self.s.borrow().page.as_ref().map(|p| p.drive.clone()).unwrap_or_default()
    }

    /// Into one of the folders in the list beside, and straight to what's in it unless that's known already.
    fn go_in(&self, name: &str) {
        {
            let mut s = self.s.borrow_mut();
            s.within.push(name.into());
            s.said = Default::default();
        }
        self.details();
        if self.ui.upgrade().is_some_and(|ui| {
            let disk = ui.global::<Disk>();
            disk.get_inside().row_count() == 0 && disk.get_can_look() && !disk.get_looking()
        }) {
            self.look();
        }
    }

    /// Back to the folder that one is in.
    fn go_up(&self) {
        {
            let mut s = self.s.borrow_mut();
            s.within.pop();
            s.said = Default::default();
        }
        self.details();
    }

    fn open_folder(&self) {
        if self.ui.upgrade().is_some_and(|ui| ui.global::<Disk>().get_files()) {
            return self.show_file();
        }
        if self.sample.get() { return; }
        let Some(path) = self.s.borrow().here() else { return };
        if matches!(self.drive(), Drive::StandIn(_)) {
            return self.say("File Explorer is outside this fixture.", true);
        }
        match (self.show)(path.trim_end_matches('|')) {
            Ok(()) => self.say("", false),
            Err(why) => {
                (self.log)(&format!("FAILED disk, opening a folder: {why}"));
                self.say(&why, true)
            }
        }
    }

    fn look(&self) {
        let Some(path) = self.s.borrow().here() else { return };
        let drive = self.drive();
        let real = drive.real(&path).filter(|real| match &drive {
            // Not through a link that leads out of it either. One that's gone is said by looking.
            Drive::StandIn(root) => std::fs::canonicalize(root).is_ok_and(|root| std::fs::canonicalize(real).map_or(true, |real| real.starts_with(root))),
            _ => true,
        });
        let Some(real) = real else { return self.say("This folder is outside the fixture.", true) };
        let (window, of) = (self.ui.clone(), path.clone());
        let request = self.look_request.get().wrapping_add(1);
        self.look_request.set(request);
        let going = look(&real.to_string_lossy(), move |news| {
            let path = of.clone();
            let _ = show(&window, move |_| {
                if let Some(d) = STATE.with(|s| s.borrow().clone()) {
                    if d.look_request.get() == request { d.heard(&path, news); }
                }
            });
        });
        // One at a time. Starting another stops the first.
        self.s.borrow_mut().looking = Some((path, going));
        self.say("Adding it up", false);
    }

    fn heard(&self, path: &str, news: Look) {
        // Ignore updates from a stopped scan or a folder the user has left.
        if !self.s.borrow().looking.as_ref().is_some_and(|(at, _)| at == path) {
            return;
        }
        let mine = self.s.borrow().here().is_some_and(|here| here == path) && self.ui.upgrade().is_some_and(|ui| !ui.global::<Disk>().get_files());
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
                    if s.looked.len() >= 32 { s.looked.remove(0); }
                    s.looked.push((path.into(), inside, unread));
                    if mine {
                        s.said = Default::default();
                    }
                }
                self.details();
            }
            Look::Later(why) => {
                self.s.borrow_mut().looking = None;
                if mine { self.say(&why, false) } else { self.details() }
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
    pub fn found(&self, path: &str, inside: Vec<Piece>, unread: usize) {
        self.s.borrow_mut().looked.push((path.into(), inside, unread));
        self.details();
    }

    fn stop(&self) {
        let was = self.s.borrow_mut().looking.take();
        if was.is_some() {
            self.say("", false);
        }
    }
}

impl State {
    /// Every row there is in the lists of folders.
    fn rows(&self) -> impl Iterator<Item = &Row> {
        self.found.iter().chain(&self.all).chain(&self.biggest)
    }

    /// The folder beside the list: the one that's picked, by its id, or the one he went into from there.
    fn here(&self) -> Option<String> {
        self.rows().any(|r| id(r) == self.chosen).then(|| joined(&self.chosen, &self.within))
    }
}

impl Live {
    /// The scan that's going on is for a drive he's left. One that's reading the whole drive finishes by itself, so what it
    /// read isn't lost, and this drive's waits for it. One that hasn't met a file yet has nothing to lose.
    fn let_go(&mut self) {
        let (going, met) = (self.going.take(), self.met);
        self.behind = self.behind.take().filter(|_| met == 0);
        match going {
            Some(going) if met > 0 => {
                self.behind = self.from.as_ref().map(|f| (f.root.trim_end_matches('\\').into(), going));
            }
            going => going.into_iter().for_each(Updating::stop),
        }
        self.turn += 1;
        (self.met, self.why, self.failed, self.pressed) = (0, None, false, false);
    }
}

fn not_yet(page: &Page) -> String {
    format!("{} hasn't been scanned yet.", page.letter())
}

fn size_now(row: &Row) -> f64 {
    if let After::Size(gb) = row.now { gb } else { 0.0 }
}

fn page_reads_all(s: &State) -> bool {
    s.page.as_ref().is_some_and(|p| p.unread().is_empty())
}

/// What Windows' own big files are for. They're among the biggest on most PCs, and File Explorer hides them, so showing one
/// there finds nothing.
fn of_windows(path: &str) -> &'static str {
    match path.get(1..).map(str::to_lowercase).as_deref() {
        Some(r":\pagefile.sys" | r":\swapfile.sys") => "Windows uses this as extra memory. File Explorer hides it, and it can't be deleted.",
        Some(r":\hiberfil.sys") => "Windows keeps what's in memory here, for hibernation and a faster start. File Explorer hides it.",
        _ => "",
    }
}

fn name_of(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or(path)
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
