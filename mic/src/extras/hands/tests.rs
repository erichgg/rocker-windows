use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use super::super::shortcut::USUAL;
use super::*;
use crate::{Link, Mic};

/// Made-up keys, screen, and speaker.
#[derive(Clone)]
struct Fake {
    held: Rc<RefCell<HashSet<u16>>>,
    front: Rc<Cell<Front>>,
    taken: Rc<Cell<bool>>,
    told: Rc<RefCell<Vec<String>>>,
}

impl World for Fake {
    fn take(&mut self, s: &Shortcut) -> bool {
        if !self.taken.get() {
            self.told.borrow_mut().push(format!("take {s}"));
        }
        !self.taken.get()
    }
    fn let_go(&mut self) {
        self.told.borrow_mut().push("let go".into());
    }
    fn down(&self, key: u16) -> bool {
        self.held.borrow().contains(&key)
    }
    fn front(&self) -> Front {
        self.front.get()
    }
    fn sign(&mut self, sign: &Sign, _: Front) {
        self.told.borrow_mut().push(sign.head.clone());
    }
    fn sound(&mut self, which: Sound) {
        self.told.borrow_mut().push(format!("{which:?}"));
    }
}

fn mic() -> Mic {
    Mic { id: "a".into(), name: "Microphone".into(), by: "Realtek".into(), link: Link::BuiltIn, muted: Some(false), mutes_itself: Some(true), undone: None }
}

struct Desk {
    hands: Hands<Fake>,
    fake: Fake,
    asked: Arc<Mutex<Vec<bool>>>,
    now: Now,
    at: Instant,
}

const M: [u16; 3] = [VK_CONTROL.0, VK_MENU.0, b'M' as u16];
const BACK: u16 = 0x05;

impl Desk {
    fn new(settings: Settings, taken: bool) -> Desk {
        let fake = Fake { held: Default::default(), front: Rc::new(Cell::new(Front::Desktop)), taken: Rc::new(Cell::new(taken)), told: Default::default() };
        let (asked, at) = (Arc::new(Mutex::new(vec![])), Instant::now());
        let to = asked.clone();
        let hands = Hands::new(fake.clone(), settings, Arc::new(|_: &str| {}), Box::new(move |on| to.lock().unwrap().push(on)), at);
        let mut d = Desk { hands, fake, asked, now: Now { mics: vec![mic()], ..Default::default() }, at };
        let now = d.now.clone();
        d.hands.now(&now);
        d.settle();
        d.told();
        d
    }

    /// The microphones do what was asked, and say so.
    fn settle(&mut self) {
        for on in std::mem::take(&mut *self.asked.lock().unwrap()) {
            self.now.mute_all = on;
            self.now.mics.iter_mut().for_each(|m| m.muted = Some(on));
            let now = self.now.clone();
            self.hands.now(&now);
        }
    }

    /// Let time go by the way the thread does: only awake when it asked to be.
    fn pass(&mut self, ms: u64) -> usize {
        let (end, mut woke) = (self.at + Duration::from_millis(ms), 0);
        loop {
            self.hands.tick(self.at);
            self.settle();
            woke += 1;
            match self.hands.sleep(self.at) {
                Some(d) if self.at + d <= end => self.at += d.max(Duration::from_micros(1)),
                _ => break,
            }
        }
        self.at = end;
        woke
    }

    fn hold(&mut self, keys: &[u16]) {
        self.fake.held.borrow_mut().extend(keys);
    }

    fn release(&mut self) {
        self.fake.held.borrow_mut().clear();
    }

    fn told(&self) -> Vec<String> {
        std::mem::take(&mut *self.fake.told.borrow_mut())
    }

    fn open(&self) -> bool {
        self.now.mics[0].muted == Some(false)
    }

    fn handed(&mut self) {
        self.hands.handed(self.at);
        self.settle();
    }
}

fn talk() -> Settings {
    Settings { talk: true, ..Default::default() }
}

#[test]
fn a_press_mutes_with_a_sign_and_a_sound() {
    let mut d = Desk::new(Settings::default(), false);
    d.handed();
    assert_eq!((d.open(), d.told()), (false, vec!["Muted everywhere".into(), "Muted".into()]));
    d.handed();
    assert_eq!((d.open(), d.told()), (true, vec!["Your mic is on".into(), "On".into()]));
}

#[test]
fn in_a_game_that_owns_the_screen_theres_only_the_sound() {
    let mut d = Desk::new(Settings::default(), false);
    d.fake.front.set(Front::Owned);
    d.handed();
    assert_eq!(d.told(), ["Muted"]);
    // One that only fills the screen can have a sign over it.
    d.fake.front.set(Front::Full);
    d.handed();
    assert_eq!(d.told(), ["Your mic is on", "On"]);
}

#[test]
fn with_both_off_only_bad_news_gets_through() {
    let mut d = Desk::new(Settings { sign: false, sound: false, ..Default::default() }, false);
    d.handed();
    assert!(d.told().is_empty() && !d.open());
    let undo = |d: &mut Desk| {
        (d.now.mics[0].muted, d.now.mics[0].undone) = (Some(false), Some(std::time::SystemTime::now()));
        let now = d.now.clone();
        d.hands.now(&now);
        d.told()
    };
    assert_eq!(undo(&mut d), ["Something unmuted your mic"]);
    d.handed();
    d.fake.front.set(Front::Owned);
    std::thread::sleep(Duration::from_millis(2)); // a later moment than the last one
    assert_eq!(undo(&mut d), ["Wrong"], "no sign can show there, so it's heard even with sounds off");
}

#[test]
fn a_game_that_blocks_shortcuts_still_gets_one_press_for_one_press() {
    let mut d = Desk::new(Settings::default(), false);
    d.fake.front.set(Front::Full);
    d.pass(2500);
    // The game keeps Windows from handing it over, so it's only seen by looking.
    d.hold(&M);
    d.pass(100);
    assert!(!d.open());
    d.release();
    d.pass(100);
    // Both ways at once, in either order, count once.
    d.hold(&M);
    d.pass(50);
    d.handed();
    d.release();
    d.pass(50);
    assert!(d.open());
    d.hold(&M);
    d.handed();
    d.pass(50);
    assert!(!d.open());
    d.release();
    d.pass(50);
    // Other keys held as well make it another shortcut.
    d.hold(&[M[0], M[1], M[2], VK_SHIFT.0]);
    d.pass(100);
    assert!(!d.open());
}

#[test]
fn keys_already_held_when_a_game_starts_arent_a_press() {
    let mut d = Desk::new(Settings::default(), false);
    d.hold(&M);
    d.fake.front.set(Front::Full);
    d.pass(3000);
    assert!(d.open());
}

#[test]
fn it_sleeps_when_nothing_needs_it() {
    let mut d = Desk::new(Settings::default(), false);
    let woke = d.pass(60_000);
    assert!(woke <= 32, "{woke} times in a minute on the desktop");
    let mut d = Desk::new(Settings { shortcut_on: false, ..Default::default() }, false);
    assert_eq!((d.pass(60_000), d.hands.sleep(d.at)), (1, None), "and never with the shortcut off");
}

#[test]
fn a_shortcut_another_program_has_is_taken_once_its_free() {
    let mut d = Desk::new(Settings::default(), true);
    d.pass(5000);
    assert!(d.hands.brain.keys.is_empty(), "the button doesn't promise one that isn't ours");
    d.fake.taken.set(false);
    d.pass(3000);
    assert_eq!((d.told(), d.hands.brain.keys.as_str()), (vec!["take Ctrl+Alt+M".into()], "Ctrl Alt M"));
}

#[test]
fn changing_it_lets_the_old_one_go() {
    let mut d = Desk::new(Settings::default(), false);
    let new = Shortcut { shift: true, alt: false, ..USUAL };
    d.hands.set(Settings { shortcut: new, ..Default::default() }, d.at);
    assert_eq!((d.told(), d.hands.brain.keys.as_str()), (vec!["let go".into(), "take Ctrl+Shift+M".into()], "Ctrl Shift M"));
    d.hands.set(Settings { shortcut_on: false, ..Default::default() }, d.at);
    assert_eq!((d.told(), d.hands.brain.keys.as_str()), (vec!["let go".into()], ""));
}

#[test]
fn push_to_talk_follows_the_key_and_closes_when_it_cant_be_read() {
    let mut d = Desk::new(talk(), false);
    assert!(!d.open(), "it starts muted");
    d.hold(&[BACK]);
    d.pass(20);
    assert!(d.open());
    d.pass(3000);
    assert!(d.open());
    // The lock screen: Windows says nothing is held.
    d.release();
    d.pass(250);
    assert!(!d.open());
    d.hold(&[BACK]);
    d.pass(20);
    d.hands.end();
    d.settle();
    assert!(!d.open(), "ending while it's held closes it");
}

#[test]
fn changing_settings_between_key_release_and_tick_still_closes_the_mic() {
    for new in [Settings { sound: false, ..talk() }, Settings { sign: false, ..talk() }, Settings { shortcut_on: false, ..talk() }] {
        let mut d = Desk::new(talk(), false);
        d.hold(&[BACK]);
        d.pass(20);
        assert!(d.open());
        d.release();
        // Settings messages are drained before the next keyboard sample.
        d.hands.set(new, d.at);
        d.pass(100);
        assert!(d.open(), "don't cut off the end of the word");
        d.pass(150);
        assert!(!d.open(), "lost a release while applying {new:?}");
    }
}

#[test]
fn replacing_a_held_talk_key_mutes_until_a_fresh_press() {
    const FORWARD: u16 = 0x06;
    for held in [false, true] {
        let mut d = Desk::new(talk(), false);
        d.hold(&[BACK]);
        d.pass(20);
        assert!(d.open());
        if held { d.hold(&[FORWARD]); }
        d.hands.set(Settings { talk_key: FORWARD, ..talk() }, d.at);
        d.pass(20);
        assert!(!d.open());
        d.release();
        d.pass(20);
        d.hold(&[FORWARD]);
        d.pass(20);
        assert!(d.open());
        d.release();
        d.pass(250);
        assert!(!d.open());
    }
}

#[test]
fn a_talk_key_already_held_when_its_turned_on_doesnt_open_it() {
    let mut d = Desk::new(Settings::default(), false);
    d.hold(&[BACK]);
    d.hands.set(talk(), d.at);
    d.settle();
    d.pass(1000);
    assert!(!d.open());
    d.release();
    d.pass(50);
    d.hold(&[BACK]);
    d.pass(50);
    assert!(d.open());
}
