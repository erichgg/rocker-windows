//! Double-clicks the Library with real window messages, on the hidden desktop and with no pointer:
//! `PC_MAP_PAIRS=FILE pc-map time-rows`. It writes counts to FILE, never a name. With `PC_MAP_PAIRS_BARE=1` the guard in
//! `turn` is left out, so the same run shows what happens without it.
use super::{FINDS, Here, LIST, Library, ONLY_LOOK, ORDER, Page, READ, SHELVES, USED, library, settled};
use crate::Main;
use slint::ComponentHandle;
use std::io::Write;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Where it's told to write, if this is that run.
pub fn asked() -> Option<std::path::PathBuf> { (std::env::args().nth(1).as_deref() == Some("time-rows")).then(|| std::env::var_os("PC_MAP_PAIRS")).flatten().map(Into::into) }
pub fn bare() -> bool { asked().is_some() && std::env::var_os("PC_MAP_PAIRS_BARE").is_some() }

/// What a click left: where he is, and what the map has picked.
#[derive(Clone, PartialEq)]
struct Left { library: bool, here: Here, map: (Option<u32>, f32) }
impl Left {
    /// Which parts differ, by name, with nothing he typed.
    fn differs(&self, o: &Left) -> String {
        let (a, b) = (&self.here, &o.here);
        let mut v = vec![format!("page {} {}", a.page, b.page)];
        for (n, is) in [("view", self.library != o.library), ("map", self.map != o.map), ("typed", a.typed != b.typed), ("kind", a.kind != b.kind), ("by", a.by != b.by), ("sort", a.sort != b.sort), ("filter", a.filter != b.filter), ("chat", a.chat != b.chat), ("picked", a.picked != b.picked), ("span", a.span != b.span), ("tab", (a.used_sort, a.used_tab, a.state) != (b.used_sort, b.used_tab, b.state))] { if is { v.push(n.into()) } }
        v.join(" ")
    }
}
struct Seen { left: Left, page: i32, still: bool, ids: Vec<i64>, size: (i32, i32) }

/// Where each try starts. The last is a report opened from a list, which has a Next.
#[derive(Clone, Copy, PartialEq)]
enum From { Page(i32), Report, Listed }

/// `by` is how the shelves were grouped at first, so a click that changes it doesn't last into the next try.
struct Hand { ui: slint::Weak<Main>, window: isize, by: i32 }

impl Hand {
    fn ask(&self, first: impl FnOnce(&mut Library) + Send + 'static) -> Seen {
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = self.ui.upgrade_in_event_loop(move |ui| {
            let l = library().expect("the Library");
            let mut l = l.borrow_mut();
            first(&mut l);
            let s = ui.window().size();
            let map = { let a = l.app.borrow(); (a.picked, a.hand.cam.zoom()) };
            let ids = l.ids.iter().map(|i| l.desk.piece(*i).id).collect();
            let page = ui.global::<Page>().get_page();
            let left = Left { library: ui.get_library(), here: l.here.clone(), map };
            drop(l);
            let _ = tx.send(Seen { left, page, still: settled(), ids, size: (s.width as i32, s.height as i32) });
        });
        rx.recv().expect("the window's answer")
    }
    fn see(&self) -> Seen { self.ask(|_| ()) }
    /// Waits until what's on the page is where he is.
    fn still(&self) -> Seen {
        for _ in 0..200 { let s = self.see(); if s.still && s.page == s.left.here.page { return s } wait(10) }
        self.see()
    }
    /// What's left once the map has stopped gliding too, which a click on it sets off.
    fn rests(&self) -> Left {
        let mut was = self.still().left;
        for _ in 0..40 { wait(120); let now = self.see().left; if now == was { return now } was = now }
        was
    }
    fn start(&self, at: From) -> Seen {
        let page = match at { From::Page(p) => p, From::Report => SHELVES, From::Listed => LIST };
        let by = self.by;
        // A list keeps how far down it was, so it's left first, and each try finds it at the top.
        if page != SHELVES { self.ask(|l| { l.here = Here { page: SHELVES, state: -1, ..Default::default() }; l.show(); l.ui.upgrade().expect("the window").window().request_redraw(); }); self.still(); }
        self.ask(move |l| {
            l.here = Here { page, state: -1, by, ..Default::default() };
            (l.back, l.ahead) = (vec![], vec![]);
            l.app.borrow_mut().picked = None;
            let ui = l.ui.upgrade().expect("the window");
            ui.set_library(true);
            l.show();
            ui.window().request_redraw();
        });
        if let From::Page(_) = at { return self.see() }
        self.still();
        self.ask(move |l| {
            let of = if at == From::Listed { l.ids.clone() } else { (0..l.desk.books.pieces.len() as u32).collect() };
            let i = of.into_iter().find(|i| !l.desk.piece(*i).shut() && !l.desk.piece(*i).gone).expect("a report to read");
            l.read(i);
            l.show();
        });
        self.still()
    }
    fn click(&self, at: (i32, i32), held: u64) {
        let (w, p) = (HWND(self.window as _), LPARAM((at.1 as isize) << 16 | at.0 as isize));
        // SAFETY: the window is this process's own, on the hidden desktop.
        unsafe {
            PostMessageW(Some(w), WM_LBUTTONDOWN, WPARAM(1), p).expect("a press");
            if held > 0 { wait(held) }
            PostMessageW(Some(w), WM_LBUTTONUP, WPARAM(0), p).expect("a press");
        }
    }
    /// Two clicks whose presses are this far apart.
    fn pair(&self, at: (i32, i32), apart: u64) -> Seen {
        let t = Instant::now();
        self.click(at, 25);
        wait(apart.saturating_sub(t.elapsed().as_millis() as u64));
        self.click(at, 25);
        wait(60);
        self.still()
    }
    /// Every place where one click changes something, and what it leaves.
    fn places(&self, at: From, size: (i32, i32)) -> Vec<((i32, i32), Left)> {
        let mut all = vec![];
        let was = self.start(at).left;
        wait(80);
        let mut y = 12;
        while y < size.1 - 4 {
            let mut x = 20;
            while x < size.0 - 10 {
                self.click((x, y), 0);
                let now = self.see().left;
                if now != was { all.push(((x, y), now)); self.start(at); }
                x += if y < 70 { 34 } else if x < 200 { 60 } else { 96 };
            }
            y += if y < 70 { 13 } else if matches!(at, From::Page(_)) { 27 } else { 54 };
        }
        all
    }
}

/// Adds a line, so a run that's stopped still says how far it got.
fn say(file: &std::path::Path, line: &str) { if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) { let _ = writeln!(f, "{line}"); } }

fn wait(ms: u64) { std::thread::sleep(Duration::from_millis(ms)) }
/// That many of them, spread evenly.
fn some<T: Clone>(all: &[T], most: usize) -> Vec<T> { if all.len() <= most { all.to_vec() } else { (0..most).map(|i| all[i * all.len() / most].clone()).collect() } }

pub fn run(ui: &Main, file: std::path::PathBuf) {
    // A click can ask for a folder or a chat to be opened, and here nothing is.
    ONLY_LOOK.store(true, Relaxed);
    // SAFETY: the desktop stays open as long as the window's thread.
    let desk = unsafe { GetThreadDesktop(windows::Win32::System::Threading::GetCurrentThreadId()) }.expect("this desktop").0 as usize;
    let ui = ui.as_weak();
    std::thread::Builder::new().name("click timing".into()).spawn(move || {
        // SAFETY: this thread has no window yet, and only looks for the one this process made.
        unsafe { SetThreadDesktop(HDESK(desk as _)) }.expect("the hidden desktop");
        let mut hand = Hand { ui, window: 0, by: 0 };
        let begun = Instant::now();
        while !hand.see().still || hand.window == 0 {
            if begun.elapsed().as_secs() > 60 { say(&file, &format!("FAILED: window found {}, Library filled {}", hand.window != 0, hand.see().still)); std::process::exit(1) }
            wait(100);
            // SAFETY: as above.
            unsafe {
                // Another map can be up on this desktop, so it looks through all of them for its own.
                let (name, mut at) = (windows::core::HSTRING::from(crate::NAME), None);
                while let Ok(h) = FindWindowExW(None, at, None, &name) { let mut pid = 0; GetWindowThreadProcessId(h, Some(&mut pid)); if pid == std::process::id() { hand.window = h.0 as isize; break } at = Some(h) }
            }
        }
        wait(500);
        hand.by = hand.see().left.here.by;
        let said = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tries(&hand, &file))).is_ok();
        if !said { say(&file, "FAILED: it stopped partway") }
        std::process::exit(0)
    }).expect("a thread");
}

/// `PC_MAP_PAIRS_ONLY=shelves` or `=pages` does that half, and `=few` only the side and the
/// list.
fn tries(hand: &Hand, file: &std::path::Path) {
    let only = std::env::var("PC_MAP_PAIRS_ONLY").unwrap_or_default();
    match only.as_str() {
        "few" => pages(hand, file, true),
        "pages" => pages(hand, file, false),
        "shelves" => shelves(hand, file),
        _ => { shelves(hand, file); pages(hand, file, false) }
    }
    say(file, "done");
}

fn shelves(hand: &Hand, file: &std::path::Path) {
    // SAFETY: only asks for his setting.
    let soon = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() } as u64;
    let size = hand.see().size;
    say(file, &format!("guard {}, window {} x {}, a pair is within {soon} ms", if bare() { "LEFT OUT" } else { "on" }, size.0, size.1));
    let shelf = From::Page(SHELVES);

    let mut spots: Vec<((i32, i32), Left)> = hand.places(shelf, size).into_iter().filter(|(_, l)| l.library && l.here.page == READ).collect();
    let mut had = vec![];
    spots.retain(|(_, l)| { let new = !had.contains(&l.here.picked); if new { had.push(l.here.picked) } new });
    let mut spots = some(&spots, 36);
    // Places somebody found by hand, as `X,Y X,Y`.
    for at in std::env::var("PC_MAP_PAIRS_AT").unwrap_or_default().split(' ').filter_map(|s| { let (x, y) = s.split_once(',')?; Some((x.parse().ok()?, y.parse().ok()?)) }) {
        hand.start(shelf);
        hand.still();
        hand.click(at, 0);
        let left = hand.see().left;
        say(file, &format!("by hand, {at:?}: one click {}", if left.here.page == READ { "opens a report" } else { "opens nothing" }));
        if left.here.page == READ { spots.push((at, left)) }
    }
    for apart in [60, 120, 250, 400] {
        let mut wrong = vec![];
        for (at, one) in &spots {
            hand.start(shelf);
            hand.still();
            wait(40);
            if hand.pair(*at, apart).left != *one { wrong.push(*at) }
        }
        say(file, &format!("shelves, {apart} ms: {} of {} opened the report under the first click, wrong at {wrong:?}", spots.len() - wrong.len(), spots.len()));
    }

    // A new click somewhere else, as soon as the report shows.
    let read = hand.start(From::Report).left;
    let back = (16..52).step_by(9).flat_map(|y| (190..700).step_by(20).map(move |x| (x, y))).find(|at| { hand.click(*at, 0); let l = hand.see().left; if l == read { return false } hand.start(From::Report); l.library && l.here.page == SHELVES });
    if let Some(back) = back {
        let (mut good, mut soonest, mut latest) = (0, u128::MAX, 0);
        for (at, _) in &spots {
            hand.start(shelf);
            hand.still();
            wait(40);
            let t = Instant::now();
            hand.click(*at, 25);
            while hand.see().page != READ && t.elapsed().as_secs() < 3 { wait(4) }
            let took = t.elapsed().as_millis();
            (soonest, latest) = (soonest.min(took), latest.max(took));
            hand.click(back, 25);
            wait(30);
            good += (hand.still().left.here.page == SHELVES) as usize;
        }
        say(file, &format!("one click on Back, {soonest} to {latest} ms after the first press: {good} of {} went back", spots.len()));
    } else { say(file, "FAILED: no Back to press") }

    // The same place, once it's too late to be a double-click.
    let (mut did, few) = (0, some(&spots, 36));
    for (at, one) in &few {
        hand.start(shelf);
        hand.still();
        wait(40);
        did += (hand.pair(*at, soon + 60).left != *one) as usize;
    }
    say(file, &format!("the same place {} ms later: {did} of {} did what's there on the new page", soon + 60, few.len()));

}

/// The places the first person to break it found, in a window of 1920 by 1040.
fn named(hand: &Hand, file: &std::path::Path) {
    let shelf = From::Page(SHELVES);
    for (name, at, spot) in [("the small map", shelf, (60, 910)), ("the Map tab", shelf, (60, 30)), ("a line at the side", shelf, (80, 549)), ("All finds", shelf, (1854, 87)), ("All N on a shelf", shelf, (820, 363)), ("More on this", From::Report, (380, 345))] {
        for apart in [60, 120, 250, 400] {
            let start = hand.start(at).left;
            hand.still();
            wait(600);
            hand.click(spot, 25);
            wait(100);
            let one = hand.rests();
            hand.start(at);
            hand.still();
            wait(600);
            hand.pair(spot, apart);
            let two = hand.rests();
            say(file, &format!("{name}, {apart} ms: {}{}", if two == one { "right".into() } else { format!("WRONG: {}", one.differs(&two)) }, if one == start { ", and one click does nothing there" } else { "" }));
        }
    }
}

/// Two quick clicks on two lines at the side. It should end where the two would, had nothing moved.
fn side(hand: &Hand, file: &std::path::Path) {
    let shelf = From::Page(SHELVES);
    // SAFETY: only asks for his setting.
    let soon = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() } as u64;
    let start = hand.start(shelf).left;
    let lines = |h: &Hand| { let (tx, rx) = std::sync::mpsc::channel(); h.ask(move |_| { let _ = tx.send(super::turn::lines()); }); rx.recv().expect("the lines") };
    let mut all = vec![];
    for y in (120..900).step_by(27) { hand.start(shelf); hand.still(); wait(40); hand.click((60, y), 0); if hand.see().left != start { all = lines(hand); break } }
    if all.len() < 12 { return say(file, "FAILED: no lines at the side") }
    let all: Vec<_> = all.into_iter().filter(|l| l.what != super::NEW).collect();
    let mid = |l: &super::turn::Line| (60, ((l.top + l.foot) / 2.) as i32);
    for apart in [120, 300] {
        let (mut good, mut wrong) = (0, vec![]);
        for n in 0..20 {
            let (a, b) = (all[(n * 7 + 1) % all.len()], all[(n * 5 + 3) % all.len()]);
            if a == b { good += 1; continue }
            hand.start(shelf);
            let want = hand.ask(move |l| { l.place(a.what, a.id); l.place(b.what, b.id) });
            let want = { drop(want); hand.see().left };
            hand.start(shelf);
            hand.still();
            // The try before can have pressed this very line last, and that would make this press the second of a pair.
            wait(soon + 60);
            let t = Instant::now();
            hand.click(mid(&a), 25);
            wait(u64::saturating_sub(apart, t.elapsed().as_millis() as u64));
            hand.click(mid(&b), 25);
            wait(60);
            let got = hand.still().left;
            // Which row it picks by itself isn't his click.
            let but = |l: &Left| Here { picked: None, ..l.here.clone() };
            if got.library && but(&got) == but(&want) { good += 1 } else {
                wrong.push((mid(&a), mid(&b)));
                let end = |l: &Left| (l.here.page, l.here.kind, l.here.filter);
                hand.start(shelf);
                hand.still();
                hand.click(mid(&a), 25);
                wait(60);
                let one = hand.still().left;
                say(file, &format!("  from {a:?} to {b:?}: {}. It ended at {:?} and should at {:?}. The first alone leaves {:?}", got.differs(&want), end(&got), end(&want), end(&one)));
            }
        }
        say(file, &format!("two lines at the side, {apart} ms: {good} of 20 went to the second, wrong at {wrong:?}"));
    }
}

fn pages(hand: &Hand, file: &std::path::Path, few: bool) {
    let size = hand.see().size;
    // SAFETY: only asks for his setting.
    let soon = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() } as u64;
    side(hand, file);
    if size == (1920, 1040) && !few { named(hand, file) }
    for (name, at) in [("shelves", From::Page(SHELVES)), ("list", From::Page(LIST)), ("use", From::Page(USED)), ("order", From::Page(ORDER)), ("finds", From::Page(FINDS)), ("report", From::Report), ("report from a list", From::Listed)] {
        if few && at != From::Page(LIST) { continue }
        let start = hand.start(at);
        // One place for each thing a click can leave, and a report under a report counts once for each place.
        let mut all = hand.places(at, size);
        let mut had: Vec<Left> = vec![];
        all.retain(|(_, l)| { let new = !had.contains(l); if new { had.push(l.clone()) } new });
        let found = all.len();
        let (all, mut same, mut opened, mut next, mut wrong) = (some(&all, 40), 0, 0, 0, vec![]);
        for (spot, _) in &all {
            hand.start(at);
            hand.still();
            wait(40);
            // Clicked again by itself: while every place was being tried, two on one row could come as a pair.
            hand.click(*spot, 25);
            wait(60);
            let one = &hand.still().left;
            hand.start(at);
            hand.still();
            wait(soon);
            let two = hand.pair(*spot, 120).left;
            let on = |l: &Left| start.ids.iter().position(|i| Some(*i) == l.here.picked);
            let row = one.library && one.here.page == start.left.here.page && one.here.page != READ && (Here { picked: None, ..one.here.clone() }) == (Here { picked: None, ..start.left.here.clone() });
            if two == *one { same += 1 }
            else if row && two.here.page == READ && two.here.picked == one.here.picked { opened += 1 }
            else if at == From::Listed && on(one) == on(&start.left).map(|n| n + 1) && on(&two) == on(&start.left).map(|n| n + 2) { next += 1 }
            else { wrong.push((*spot, one.differs(&two))) }
        }
        say(file, &format!("{name}: {} of {found} places tried, {same} left what one click leaves, {opened} rows opened, {next} went on with Next, wrong at {wrong:?}", all.len()));
    }
}
