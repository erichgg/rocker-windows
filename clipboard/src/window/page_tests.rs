//! The page's keys, with a refresh that arrives before he has seen it.
use super::*;
use crate::board::{Copied, Raw, What};
use crate::win::{Back, now};
use std::sync::Mutex;

struct Quiet;
impl crate::Host for Quiet {
    fn log(&self, _: &str) {}
}

/// Every text and picture that was put on the clipboard. No clipboard is touched.
#[derive(Default)]
struct Hand(Mutex<Vec<String>>, std::sync::atomic::AtomicBool);
impl crate::Doer for Hand {
    fn put(&self, back: Back) -> Result<(), String> {
        if self.1.load(std::sync::atomic::Ordering::Relaxed) { return Err("Another app has the clipboard.".into()); }
        self.0.lock().unwrap().push(back.text.unwrap_or("a picture".into()));
        Ok(())
    }
    fn paste(&self, _: isize) -> Result<(), String> { Err("Not in this test".into()) }
    fn turn(&self, _: bool) {}
}

/// The page as the tray has it. `see` is the window drawing the last answer and saying so.
struct Visit {
    ui: Ui<Page>,
    seen: Targets,
    /// What the window drew last said that Enter turns history on. It sends that with the key.
    offered: bool,
    hand: Arc<Hand>,
    folder: std::path::PathBuf,
}

impl Visit {
    /// `rows` copies, the newest first, called "row 1" and on. The one numbered `picture` is one.
    fn new(name: &str, rows: usize, picture: usize) -> Visit {
        let folder = std::env::temp_dir().join(format!("rocker-page-{name}-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let hand = Arc::new(Hand::default());
        let clips = crate::Clipboard::with_doer(&folder, Arc::new(Quiet), hand.clone());
        clips.turn(true);
        for i in (1..=rows).rev() {
            let what = if i == picture {
                What::Picture(Raw::Png(picture::to_png(&Picture { wide: 16, tall: 9, dots: [61, 182, 160, 255].repeat(16 * 9) }).unwrap()))
            } else {
                What::Text { text: format!("row {i}"), rich: [None, None] }
            };
            clips.core().keeper.copied(Copied { what, from: None, when: now() - i as u64 * 60 });
        }
        clips.core().keeper.finish();
        let screen = Screen { at: [0, 0], size: [900, 560], work_bottom: 560, scale: 1. };
        let mut shape = Shape::new(screen, 1., 1.);
        (shape.rem, shape.wide, shape.room, shape.most) = (14., 900., 560., 560.);
        let ui = Ui::embedded(clips.core().clone(), shape);
        let seen = ui.opened();
        Visit { ui, seen, offered: false, hand, folder }
    }

    fn see(&mut self) { (self.seen, self.offered) = (self.ui.targets(), self.ui.win.get_offers()); }
    fn arrow(&mut self, by: i32) { self.ui.page_step(&mut self.seen, by, false); }
    fn press(&mut self, action: &str, arg: &str) { self.ui.page_input(&mut self.seen, action, arg, (action == "do" && self.offered) as usize); }
    fn forget(&self, id: u64) { self.ui.core.keeper.with(|s| s.forget(id)).unwrap(); }
    fn chosen(&self) -> (u64, String) { self.ui.current().map(|i| (i.id, i.head.text.clone())).unwrap() }
    fn put(&self) -> Vec<String> { self.hand.0.lock().unwrap().clone() }
    fn on(&self) -> bool { self.ui.core.keeper.is_on() }

    fn end(self) {
        self.ui.core.keeper.stop();
        let folder = self.folder.clone();
        drop(self);
        std::fs::remove_dir_all(folder).unwrap();
    }
}

/// Taking away "The list changed" leaves room for another row. When that one has gone too, the list moves up, and Enter has to
/// be for the one he saw all the same.
#[test]
fn enter_copies_the_one_he_saw_when_its_message_goes_and_a_row_has_gone() {
    for (key, picture) in [("enter", 0), ("enter-plain", 0), ("enter", 16), ("enter-plain", 16)] {
        let mut v = Visit::new(&format!("shift-{key}-{picture}"), 25, picture);
        v.see();
        v.arrow(14);
        v.see();
        let was = v.chosen();
        assert_eq!(was.1, "row 15");
        v.forget(was.0);
        v.press("refresh", "");
        v.press("do", key);
        assert!(v.put().is_empty(), "{key} copied one he hadn't seen");
        assert!(v.ui.trouble.starts_with("The list changed"));
        v.see();
        let saw = v.chosen();
        assert_ne!(saw.0, was.0);
        // The row just above the ones he can see goes, and no refresh has said so yet.
        assert!(v.seen.from > 0, "every row fits, so this shows nothing");
        let above = v.ui.index[v.seen.from - 1].0;
        v.forget(above);
        v.press("do", key);
        let right: &[String] = &match (picture, key) { (0, _) => vec![saw.1], (_, "enter") => vec!["a picture".to_string()], _ => vec![] };
        assert_eq!(v.put(), right, "{key}, with a picture: {}", picture > 0);
        assert!(v.ui.trouble.is_empty() && v.ui.win.trouble.borrow().is_empty(), "it still says the list changed");
        v.end();
    }
}

/// The last copy goes with history off, and the page is empty before he has seen that. His Enter was for the copy.
#[test]
fn enter_never_turns_history_on_from_a_page_he_hasnt_seen_empty() {
    for keys in [&[][..], &["down"], &["up"], &["escape"], &["a", ""]] {
        let mut v = Visit::new(&format!("off-{}", keys.join("-").replace('a', "typed")), 1, 0);
        v.ui.core.turn(false);
        v.press("refresh", "");
        v.see();
        v.forget(v.chosen().0);
        v.press("refresh", "");
        for key in keys {
            match *key {
                "down" => v.arrow(1),
                "up" => v.arrow(-1),
                "escape" => v.press("escape", ""),
                typed => v.press("edit", typed),
            }
        }
        v.press("do", "enter");
        assert!(!v.on(), "Enter turned history on, after {keys:?}");
        // Once he has seen it, Enter is how it's turned on, and Shift+Enter isn't.
        v.see();
        v.press("do", "enter-plain");
        assert!(!v.on());
        v.press("do", "enter");
        assert!(v.on(), "Enter did nothing on a page that says it turns history on, after {keys:?}");
        v.end();
    }
}

/// The page opens empty, and Enter is there before the first drawing.
#[test]
fn enter_before_the_first_drawing_leaves_history_off() {
    let mut v = Visit::new("first", 0, 0);
    v.ui.core.turn(false);
    v.press("refresh", "");
    v.seen = v.ui.opened();
    v.press("do", "enter");
    assert!(!v.on());
    v.see();
    v.press("do", "enter");
    assert!(v.on());
    v.end();
}

/// Another app has the clipboard for a moment. Trying again has to be for the same copy.
#[test]
fn a_copy_that_fails_leaves_the_same_one_chosen() {
    let mut v = Visit::new("busy", 25, 0);
    v.see();
    v.arrow(14);
    v.see();
    let was = v.chosen();
    // One above it goes meanwhile, so the same place in the list is another copy.
    v.forget(v.ui.index[0].0);
    v.hand.1.store(true, std::sync::atomic::Ordering::Relaxed);
    v.press("do", "enter");
    assert!(v.ui.trouble.starts_with("Couldn’t copy"), "{}", v.ui.trouble);
    assert_eq!(v.chosen(), was);
    v.hand.1.store(false, std::sync::atomic::Ordering::Relaxed);
    v.see();
    v.press("do", "enter");
    assert_eq!(v.put(), [was.1]);
    v.end();
}

/// The page says Enter turns history on, and a space he can't see in the box doesn't change that.
#[test]
fn enter_turns_history_on_when_only_a_space_is_typed() {
    let mut v = Visit::new("space", 0, 0);
    v.ui.core.turn(false);
    v.press("refresh", "");
    v.press("edit", " ");
    v.see();
    assert!(v.ui.note(v.ui.typed().trim()).contains("Press Enter to turn it on"));
    v.press("do", "enter");
    assert!(v.on());
    v.end();
}

/// "Clear 2?" is about one set of copies. A new copy and an old one that goes leave two again, and it's another set.
#[test]
fn every_set_of_copies_has_its_own_number() {
    for typed in ["", "row 2", "nothing like it"] {
        let mut v = Visit::new(&format!("set-{}", typed.len()), 25, 0);
        if !typed.is_empty() { v.press("edit", typed); }
        v.see();
        let mut had = vec![*v.ui.win.edition.borrow()];
        let mut shape = v.ui.shape;
        (shape.room, shape.most) = (940., 940.);
        v.ui.lay_out(shape, false);
        v.press("down", "");
        v.press("refresh", "");
        assert_eq!(*v.ui.win.edition.borrow(), had[0], "it asks again when only the window or the choice changed");
        for step in 0..3 {
            match step {
                0 => { v.ui.core.keeper.copied(Copied { what: What::Text { text: "one more".into(), rich: [None, None] }, from: None, when: now() }); v.ui.core.keeper.finish(); }
                1 => v.forget(v.ui.index.last().unwrap().0),
                _ => { let id = v.ui.index[0].0; v.ui.core.keeper.with(|s| s.pin(id, true, now())).unwrap(); }
            }
            v.press("refresh", "");
            let edition = *v.ui.win.edition.borrow();
            assert!(!had.contains(&edition), "it has the number of an earlier set");
            had.push(edition);
        }
        // Seen before all that, so it isn't what's there now.
        v.ui.page_input(&mut v.seen, "clear", "", 1);
        assert_eq!(v.ui.core.keeper.with(|s| Ok(s.index().len())).unwrap(), 25);
        assert!(v.ui.trouble.contains("The list changed"));
        v.see();
        v.ui.page_input(&mut v.seen, "clear", "", 1);
        assert_eq!(v.ui.core.keeper.with(|s| Ok(s.index().len())).unwrap(), 0);
        v.end();
    }
}

/// One he pinned can't be read for a moment, so it isn't in the list. Clearing everything would still take it.
#[test]
fn clear_counts_a_copy_that_cant_be_read() {
    let mut v = Visit::new("unread", 2, 0);
    let last = v.ui.index[1].0;
    v.ui.core.keeper.with(|s| s.pin(last, true, now())).unwrap();
    v.press("refresh", "");
    let at = v.ui.index.iter().position(|i| i.0 == last).unwrap();
    v.ui.index.remove(at);
    v.ui.search();
    v.ui.update();
    assert_eq!((*v.ui.win.count.borrow(), *v.ui.win.all.borrow(), *v.ui.win.loose.borrow()), (1, 2, 1), "in the list, kept, and not pinned");
    v.end();
}

/// A search reads the whole list again, and finds a copy the window hadn't heard of. Clear has to be about that one as well.
#[test]
fn clear_works_after_a_search_finds_a_new_copy() {
    for all in [0, 1] {
        let mut v = Visit::new(&format!("found-{all}"), 25, 0);
        v.see();
        let edition = *v.ui.win.edition.borrow();
        v.ui.core.keeper.copied(Copied { what: What::Text { text: "row 26".into(), rich: [None, None] }, from: None, when: now() });
        v.ui.core.keeper.finish();
        // He was only asked about 25.
        v.ui.page_input(&mut v.seen, "clear", "", all);
        assert!(v.ui.trouble.contains("The list changed"));
        v.press("edit", "");
        v.ui.core.keeper.copied(Copied { what: What::Text { text: "row 27".into(), rich: [None, None] }, from: None, when: now() });
        v.ui.core.keeper.finish();
        v.press("edit", "row");
        v.see();
        assert_eq!(*v.ui.win.all.borrow(), 27);
        assert_ne!(*v.ui.win.edition.borrow(), edition);
        v.ui.trouble = "Not everything could be cleared.".into();
        v.ui.page_input(&mut v.seen, "clear", "", all);
        assert_eq!(v.ui.core.keeper.with(|s| Ok(s.index().len())).unwrap(), 0, "Clear refused what it had counted: {}", v.ui.trouble);
        assert!(v.ui.trouble.is_empty(), "it still says it couldn't: {}", v.ui.trouble);
        v.end();
    }
}

/// The wide layout has a card for each copy, with what's in it. A list has only the first line.
#[test]
fn a_card_has_its_words_and_its_picture() {
    let mut v = Visit::new("cards", 30, 2);
    assert!(v.ui.rows.iter().all(|r| r.words.is_empty() && !r.has_picture));
    let shape = v.ui.shape;
    v.ui.lay_out(shape, true);
    assert_eq!(v.ui.rows.row_count(), CARDS);
    let (first, second) = (v.ui.rows.row_data(0).unwrap(), v.ui.rows.row_data(1).unwrap());
    assert_eq!((first.words.as_str(), first.has_picture), ("row 1", false));
    assert_eq!((second.words.as_str(), second.has_picture), ("", true));
    // The middle of it, as a square.
    assert_eq!(second.picture.size().width, second.picture.size().height);
    assert!(v.ui.win.picture.borrow().size().width == 0, "the big one isn't sent as well");
    v.ui.lay_out(shape, false);
    assert!(v.ui.rows.iter().all(|r| r.words.is_empty() && !r.has_picture));
    v.end();
}
