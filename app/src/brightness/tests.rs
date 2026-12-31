//! On made-up monitors. Nothing here reaches a real one.

use super::*;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::SeqCst};
use std::time::Instant;

struct Desk {
    screens: Mutex<Vec<(Found, u32, u32)>>,
    sent: Mutex<Vec<(String, u32)>>,
    takes: AtomicU32,
    refuses: Mutex<bool>,
    silent: Mutex<Vec<String>>,
    /// The id of one that never answers at all.
    stuck: Mutex<String>,
    reads: AtomicUsize,
    /// Goes to the nearest of these many levels.
    steps: AtomicU32,
}

fn found(id: &str, name: &str, left: i32) -> Found {
    Found { id: id.into(), name: name.into(), main: left == 0, at: [left, 0, left + 100, 100] }
}

fn desk(screens: &[(&str, &str, u32, u32)]) -> Arc<Desk> {
    let screens = screens.iter().enumerate().map(|(i, s)| (found(s.0, s.1, i as i32 * 100), s.2, s.3)).collect();
    Arc::new(Desk { screens: Mutex::new(screens), sent: Mutex::default(), takes: AtomicU32::new(2), refuses: Mutex::new(false), silent: Mutex::default(), stuck: Mutex::default(), reads: AtomicUsize::new(0), steps: AtomicU32::new(1) })
}

impl Desk {
    fn answers(&self, id: &str) -> bool {
        while *lock(&self.stuck) == id { thread::sleep(Duration::from_millis(5)); }
        thread::sleep(Duration::from_millis(self.takes.load(SeqCst) as u64));
        !lock(&self.silent).iter().any(|s| s == id)
    }
    fn unplug(&self, id: &str) { lock(&self.screens).retain(|s| s.0.id != id); }
    fn sent(&self) -> Vec<(String, u32)> { lock(&self.sent).clone() }
}

impl Cable for Desk {
    fn list(&self) -> Option<Vec<Found>> { Some(lock(&self.screens).iter().map(|s| s.0.clone()).collect()) }
    fn read(&self, id: &str) -> Option<(u32, u32)> {
        self.reads.fetch_add(1, SeqCst);
        if !self.answers(id) { return None; }
        lock(&self.screens).iter().find(|s| s.0.id == id).map(|s| (s.1, s.2))
    }
    fn write(&self, id: &str, level: u32) -> bool {
        lock(&self.sent).push((id.into(), level));
        if !self.answers(id) || *lock(&self.refuses) { return false; }
        let step = self.steps.load(SeqCst);
        lock(&self.screens).iter_mut().find(|s| s.0.id == id).map(|s| s.1 = level / step * step).is_some()
    }
}

fn waits() -> Waits {
    let ms = Duration::from_millis;
    Waits { sends: ms(5), tries: ms(5), settle: ms(15), again: [ms(30), ms(30), ms(30)] }
}

fn start(desk: &Arc<Desk>) -> Brightness {
    let all = Brightness::new(desk.clone(), waits(), || {});
    all.look();
    all
}

fn until(what: &str, mut is: impl FnMut() -> bool) {
    let began = Instant::now();
    while !is() {
        assert!(began.elapsed() < Duration::from_secs(10), "never: {what}");
        thread::sleep(Duration::from_millis(3));
    }
}

fn level(all: &Brightness, id: &str) -> f32 { all.rows().iter().find(|r| r.id == id).map_or(-1.0, |r| r.level) }
fn note(all: &Brightness, id: &str) -> String { all.rows().iter().find(|r| r.id == id).map_or("no row".into(), |r| r.note.into()) }
fn quiet() { thread::sleep(Duration::from_millis(250)); }

#[test]
fn looking_sets_nothing_and_does_not_go_on_asking() {
    let desk = desk(&[("a", "One", 30, 100), ("b", "Two", 40, 80)]);
    let all = start(&desk);
    until("both rows", || all.rows().len() == 2);
    assert_eq!((level(&all, "a"), level(&all, "b")), (0.3, 0.5));
    all.hold("a");
    all.let_go();
    quiet();
    let reads = desk.reads.load(SeqCst);
    quiet();
    assert_eq!(desk.reads.load(SeqCst), reads, "it asked again by itself");
    assert!(desk.sent().is_empty());
}

#[test]
fn a_drag_sends_the_newest_level_and_not_every_step() {
    let desk = desk(&[("a", "One", 0, 200), ("b", "Two", 40, 100)]);
    let all = start(&desk);
    until("both rows", || all.rows().len() == 2);
    desk.takes.store(40, SeqCst);
    all.hold("a");
    for i in 1..=100 { all.drag(i as f32 / 100.0); thread::sleep(Duration::from_millis(2)); }
    all.let_go();
    assert_eq!(level(&all, "a"), 1.0, "it jumped when he let go");
    until("it's read back", || lock(&desk.screens)[0].1 == 200 && lock(&lock(&all.0.state).screens[0].now).chosen.is_none());
    let sent = desk.sent();
    assert!(sent.len() < 20, "{} sent", sent.len());
    assert_eq!(sent.last(), Some(&("a".into(), 200)));
    assert!(sent.iter().all(|s| s.0 == "a") && sent.windows(2).all(|w| w[0].1 < w[1].1));
    assert_eq!((level(&all, "a"), note(&all, "a")), (1.0, "".into()));
}

#[test]
fn one_that_refuses_goes_back_and_says_so() {
    let desk = desk(&[("a", "One", 30, 100)]);
    let all = start(&desk);
    until("a row", || all.rows().len() == 1);
    *lock(&desk.refuses) = true;
    all.hold("a");
    all.drag(0.9);
    all.let_go();
    until("it says so", || note(&all, "a") == REFUSED);
    assert_eq!(level(&all, "a"), 0.3);
    *lock(&desk.refuses) = false;
    all.hold("a");
    assert_eq!(note(&all, "a"), "");
    all.drag(0.8);
    all.let_go();
    until("it takes the next one", || lock(&desk.screens)[0].1 == 80);
    quiet();
    assert_eq!((level(&all, "a"), note(&all, "a")), (0.8, "".into()));
}

#[test]
fn one_with_steps_shows_the_step_and_no_complaint() {
    let desk = desk(&[("a", "One", 30, 100)]);
    desk.steps.store(10, SeqCst);
    let all = start(&desk);
    until("a row", || all.rows().len() == 1);
    all.hold("a");
    all.drag(0.57);
    all.let_go();
    until("the real level", || level(&all, "a") == 0.5);
    assert_eq!(note(&all, "a"), "");
}

#[test]
fn unplugged_during_a_drag_the_level_goes_nowhere_else() {
    let desk = desk(&[("a", "Same", 30, 100), ("b", "Same", 40, 100)]);
    let all = start(&desk);
    until("both rows", || all.rows().len() == 2);
    assert_eq!(all.rows().iter().map(|r| r.name.clone()).collect::<Vec<_>>(), ["Same 1", "Same 2"]);
    all.hold("a");
    all.drag(0.6);
    until("the first level", || !desk.sent().is_empty());
    desk.unplug("a");
    // The other one takes its place on the desktop, and has the same name.
    lock(&desk.screens)[0].0 = Found { id: "b".into(), ..found("a", "Same", 0) };
    all.look();
    all.drag(0.7);
    until("one row", || all.rows().len() == 1);
    all.drag(0.9);
    all.let_go();
    quiet();
    assert_eq!((level(&all, "b"), lock(&desk.screens)[0].1), (0.4, 40));
    assert_eq!(all.rows()[0].name, "Same");
    assert!(desk.sent().iter().all(|s| s.0 == "a"));
    // This test, the list, and the one that's left each have the monitors. The unplugged one's thread has let go of them.
    until("its thread ends", || Arc::strong_count(&desk) == 3);
}

#[test]
fn taken_hold_of_while_a_look_gets_no_answer_it_keeps_its_slider() {
    let desk = desk(&[("a", "One", 30, 100)]);
    let all = start(&desk);
    until("a row", || all.rows().len() == 1);
    lock(&desk.silent).push("a".into());
    all.look();
    thread::sleep(Duration::from_millis(20));
    all.hold("a");
    all.drag(0.5);
    for _ in 0..60 {
        assert_eq!(level(&all, "a"), 0.5, "it went away under his finger");
        thread::sleep(Duration::from_millis(3));
    }
    lock(&desk.silent).clear();
    all.drag(0.6);
    all.let_go();
    until("the last level", || lock(&desk.screens)[0].1 == 60);
    quiet();
    assert_eq!((level(&all, "a"), note(&all, "a")), (0.6, "".into()));
}

#[test]
fn a_stuck_one_holds_up_neither_the_other_nor_the_end() {
    let desk = desk(&[("a", "One", 30, 100), ("b", "Two", 40, 100)]);
    *lock(&desk.stuck) = "a".into();
    let all = start(&desk);
    until("the other's row", || all.rows().len() == 1);
    for _ in 0..20 { all.look(); }
    all.hold("b");
    all.drag(0.9);
    all.let_go();
    until("the other changes", || lock(&desk.screens)[1].1 == 90);
    let began = Instant::now();
    drop(all);
    assert!(began.elapsed() < Duration::from_millis(100), "the end waited");
    *lock(&desk.stuck) = String::new();
}

#[test]
fn stuck_during_a_drag_it_still_ends_at_once() {
    let desk = desk(&[("a", "One", 30, 100)]);
    let all = start(&desk);
    until("a row", || all.rows().len() == 1);
    *lock(&desk.stuck) = "a".into();
    let began = Instant::now();
    all.hold("a");
    for i in 0..50 { all.drag(i as f32 / 50.0); }
    all.let_go();
    all.look();
    assert_eq!(all.rows().len(), 1);
    drop(all);
    assert!(began.elapsed() < Duration::from_millis(100), "it waited for the screen");
    *lock(&desk.stuck) = String::new();
}

#[test]
fn asleep_it_has_no_slider_and_after_waking_it_has_one_with_nothing_sent() {
    let desk = desk(&[("a", "One", 30, 100)]);
    let all = start(&desk);
    until("a row", || all.rows().len() == 1);
    lock(&desk.silent).push("a".into());
    all.look();
    until("no row", || all.rows().is_empty());
    let reads = desk.reads.load(SeqCst);
    quiet();
    assert_eq!(desk.reads.load(SeqCst), reads, "it went on asking");
    // It wakes slowly: Windows lists it before it answers.
    all.look();
    // Past the first tries, so it's answered only because it's asked again a little later.
    until("it's asked again", || desk.reads.load(SeqCst) >= reads + 4);
    lock(&desk.silent).clear();
    until("the row is back", || all.rows().len() == 1);
    assert_eq!(level(&all, "a"), 0.3);
    assert!(desk.sent().is_empty());
}

#[test]
fn silent_during_a_drag_it_says_so() {
    let desk = desk(&[("a", "One", 30, 100)]);
    let all = start(&desk);
    until("a row", || all.rows().len() == 1);
    lock(&desk.silent).push("a".into());
    all.hold("a");
    all.drag(0.5);
    all.let_go();
    until("it says so", || note(&all, "a") == SILENT);
    assert_eq!(level(&all, "a"), 0.3);
}

#[test]
fn a_highest_level_of_nothing_is_no_answer() {
    let desk = desk(&[("a", "One", 0, 0), ("b", "Two", 40, 100)]);
    let all = start(&desk);
    until("the other's row", || all.rows().len() == 1);
    quiet();
    assert_eq!(all.rows()[0].id, "b");
}

#[test]
fn taken_again_before_it_is_read_back_it_ends_where_he_left_it() {
    let desk = desk(&[("a", "One", 30, 100)]);
    let all = start(&desk);
    until("a row", || all.rows().len() == 1);
    desk.takes.store(15, SeqCst);
    for to in [0.9, 0.2, 0.7, 0.4, 0.6] {
        all.hold("a");
        all.look();
        all.drag(to);
        assert_eq!(level(&all, "a"), to, "a reading from before landed on it");
        thread::sleep(Duration::from_millis(12));
        assert_eq!(level(&all, "a"), to, "a reading from before landed on it");
        all.let_go();
    }
    until("the last one", || lock(&desk.screens)[0].1 == 60);
    quiet();
    assert_eq!((level(&all, "a"), note(&all, "a")), (0.6, "".into()));
}

#[test]
fn the_made_up_ones_come_from_the_test_folder() {
    let folder = std::env::temp_dir().join(format!("rocker-screens-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("screens.txt"), "a | One | 30 | 100 | 0,0,10,10 |\nb | Two | 50 | 100 | 10,0,20,10 | refuses").unwrap();
    let all = Brightness::new(cable::made_up(folder.clone()), waits(), || {});
    all.look();
    until("both rows", || all.rows().len() == 2);
    all.hold("a");
    all.drag(0.7);
    all.let_go();
    until("it's written", || std::fs::read_to_string(folder.join("screens.txt")).unwrap().contains("a | One | 70 | 100"));
    all.hold("b");
    all.drag(0.7);
    all.let_go();
    until("the other refuses", || note(&all, "b") == REFUSED);
    drop(all);
    assert_eq!(std::fs::read_to_string(folder.join("screens-sent.txt")).unwrap().trim(), "a 70");
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn blank_keeps_a_silent_display_without_a_slider_or_hardware_writes() {
    let desk = desk(&[("main", "Twin", 50, 100), ("lower", "Twin", 50, 100)]);
    lock(&desk.screens)[1].0.at = [0, 100, 100, 130];
    lock(&desk.silent).push("lower".into());
    let all = start(&desk);
    until("both desktops and main brightness", || all.displays().len() == 2 && level(&all, "main") == 0.5);
    assert_eq!(all.displays()[1].at, [0, 100, 100, 130]);
    assert_eq!(all.rows().len(), 1);
    all.hold("lower");
    all.drag(0.0);
    all.let_go();
    desk.unplug("lower");
    all.look();
    until("removed desktop", || all.displays().len() == 1);
    assert!(desk.sent().is_empty());
}
