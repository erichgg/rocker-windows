use std::time::SystemTime;

use super::*;
use crate::{App, Link, Mic};

/// Made-up microphones that do what they're told, unless they're stuck.
struct Desk {
    brain: Brain,
    now: Now,
    stuck: bool,
    at: Instant,
    /// Every sign's first line, and every sound.
    told: Vec<String>,
}

impl Desk {
    fn new(muted: bool, apps: &[(&str, State)]) -> Desk {
        let mic = Mic { id: "a".into(), name: "Microphone".into(), by: "Realtek".into(), link: Link::BuiltIn, muted: Some(muted), mutes_itself: Some(true), undone: None };
        let apps = apps.iter().map(|(n, s)| App { key: n.to_string(), name: n.to_string(), program: None, state: *s, since: None, on: vec!["a".into()], shared: false }).collect();
        let now = Now { mics: vec![mic], apps, mute_all: muted, ..Default::default() };
        let brain = Brain { keys: "Ctrl+Alt+M".into(), talk_key: "Mouse back".into(), ..Default::default() };
        let mut d = Desk { brain, now, stuck: false, at: Instant::now(), told: vec![] };
        d.news();
        assert!(d.told.is_empty(), "the first look says nothing: {:?}", d.told);
        d
    }

    fn does(&mut self, all: Vec<Do>) {
        for one in all {
            match one {
                Do::MuteAll(on) => {
                    let was = self.now.clone();
                    self.now.mute_all = on;
                    if self.stuck {
                        self.now.wrong = Some("A microphone didn't mute.".into());
                    } else {
                        self.now.mics.iter_mut().for_each(|m| (m.muted, m.undone) = (Some(on), None));
                    }
                    if was != self.now {
                        self.news();
                    }
                }
                Do::Sign(s) => {
                    let sub = [s.sub, s.keys, s.does].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ");
                    self.told.push(format!("{} / {sub}", s.head));
                }
                Do::Sound(s) => self.told.push(format!("{s:?}")),
            }
        }
    }

    fn news(&mut self) {
        let all = self.brain.changed(&self.now);
        self.does(all);
    }

    fn press(&mut self) -> Vec<String> {
        let all = self.brain.pressed(self.at);
        self.does(all);
        std::mem::take(&mut self.told)
    }

    fn key(&mut self, down: bool) {
        let all = self.brain.key(down, self.at);
        self.does(all);
    }

    fn wait(&mut self, ms: u64) -> Vec<String> {
        self.at += Duration::from_millis(ms);
        let all = self.brain.tick(self.at);
        self.does(all);
        std::mem::take(&mut self.told)
    }

    fn open(&self) -> bool {
        self.now.mics.iter().any(|m| m.muted == Some(false))
    }
}

#[test]
fn one_press_mutes_and_the_next_unmutes() {
    let mut d = Desk::new(false, &[("Discord", State::Listening)]);
    assert_eq!(d.press(), ["Muted everywhere / Ctrl+Alt+M unmutes", "Muted"]);
    assert!(!d.open() && d.brain.next().is_none());
    assert_eq!(d.press(), ["Your mic is on / Discord is listening", "On"]);
    assert!(d.open());
    assert!(d.wait(5000).is_empty());
}

#[test]
fn a_mute_that_failed_never_says_muted() {
    let mut d = Desk::new(false, &[]);
    d.stuck = true;
    assert!(d.press().is_empty(), "nothing is said until it's known");
    assert!(d.wait(300).is_empty());
    assert_eq!(d.wait(400), ["Your mic may still be on / A microphone didn't mute.", "Wrong"]);
    assert!(d.wait(5000).is_empty(), "once is enough");
}

#[test]
fn two_quick_presses_end_where_he_started() {
    let mut b = Brain::default();
    let d = Desk::new(false, &[]);
    b.changed(&d.now);
    // Neither has been read back yet.
    assert_eq!((b.pressed(d.at), b.pressed(d.at)), (vec![Do::MuteAll(true)], vec![Do::MuteAll(false)]));
}

#[test]
fn something_elses_unmute_is_said_out_loud() {
    let mut d = Desk::new(true, &[]);
    (d.now.mics[0].muted, d.now.mics[0].undone) = (Some(false), Some(SystemTime::now()));
    d.news();
    assert_eq!(std::mem::take(&mut d.told), ["Something unmuted your mic / Ctrl+Alt+M mutes it again", "Wrong"]);
    assert_eq!(d.press(), ["Muted everywhere / Ctrl+Alt+M unmutes", "Muted"]);
}

#[test]
fn talking_to_a_muted_mic_says_so_but_the_panels_button_doesnt() {
    let mut d = Desk::new(true, &[("T3 Code", State::Open)]);
    d.now.apps[0].state = State::Listening;
    d.news();
    assert_eq!(std::mem::take(&mut d.told), ["Your mic is muted / T3 Code is listening. Ctrl+Alt+M unmutes"]);
    // The panel tells the microphones itself, and "mute all" changes with it.
    d.does(vec![Do::MuteAll(false)]);
    assert!(d.told.is_empty() && d.open());
    // A button on the headset only changes the microphone.
    d.now.mics[0].muted = Some(true);
    d.news();
    assert_eq!(d.told, ["Muted everywhere / Ctrl+Alt+M unmutes", "Muted"]);
}

#[test]
fn no_microphone_still_answers() {
    let mut d = Desk::new(false, &[]);
    d.now.mics.clear();
    d.news();
    d.told.clear();
    assert_eq!(d.press(), ["No mic plugged in / The next one starts muted", "Muted"]);
}

#[test]
fn push_to_talk_is_only_open_while_its_held() {
    let mut d = Desk::new(false, &[("Discord", State::Listening)]);
    let all = d.brain.set_talk(true);
    d.does(all);
    assert!(!d.open(), "turning it on mutes");
    d.told.clear();
    d.key(true);
    assert!(d.open());
    d.key(false);
    assert!(d.open(), "the last word isn't cut");
    assert_eq!(d.wait(100), ["On"], "a sound, and no sign");
    d.key(true);
    d.wait(1000);
    assert!(d.open(), "held again before it closed");
    d.key(false);
    assert_eq!(d.wait(200), ["Muted"]);
    assert!(!d.open());
    assert!(d.wait(5000).is_empty());
    let all = d.brain.set_talk(false);
    d.does(all);
    assert!(!d.open(), "turning it off doesn't open it either");
}

#[test]
fn muting_beats_the_talk_key() {
    let mut d = Desk::new(true, &[]);
    let all = d.brain.set_talk(true);
    d.does(all);
    d.key(true);
    d.told.clear();
    assert_eq!(d.press(), ["Muted everywhere / Mouse back is off too. Ctrl+Alt+M turns it back on", "Muted"]);
    d.key(false);
    d.key(true);
    d.wait(1000);
    assert!(!d.open() && !d.brain.watches_key());
    d.key(false);
    assert_eq!(d.press(), ["Push to talk is on / Hold Mouse back to talk", "On"]);
    assert!(!d.open(), "it still takes the key");
    d.key(true);
    assert!(d.open());
}

#[test]
fn shutting_it_while_its_already_muted_answers_too() {
    let mut d = Desk::new(true, &[]);
    let all = d.brain.set_talk(true);
    d.does(all);
    assert_eq!(d.press(), ["Muted everywhere / Mouse back is off too. Ctrl+Alt+M turns it back on", "Muted"]);
    assert!(d.wait(5000).is_empty());
}

#[test]
fn a_talk_key_that_wont_close_it_is_said_out_loud() {
    let mut d = Desk::new(true, &[]);
    let all = d.brain.set_talk(true);
    d.does(all);
    d.key(true);
    d.stuck = true;
    d.key(false);
    d.told.clear();
    d.wait(200);
    assert_eq!(d.wait(700), ["Your mic may still be on / A microphone didn't mute.", "Wrong"]);
}

#[test]
fn ending_while_its_held_closes_it() {
    let mut d = Desk::new(true, &[]);
    let all = d.brain.set_talk(true);
    d.does(all);
    d.key(true);
    assert!(d.open());
    let all = d.brain.end();
    d.does(all);
    assert!(!d.open());
}

#[test]
fn the_panel_opening_it_during_push_to_talk_is_shown() {
    let mut d = Desk::new(true, &[]);
    let all = d.brain.set_talk(true);
    d.does(all);
    d.told.clear();
    d.does(vec![Do::MuteAll(false)]);
    assert_eq!(d.told, ["Your mic is on / Nobody's listening", "On"]);
}

#[test]
fn the_sign_and_panel_agree_about_software_mute() {
    for support in [Some(false), None] {
        let mut d = Desk::new(false, &[]);
        d.now.mics[0].mutes_itself = support;
        d.news();
        assert_eq!(d.press(), ["Muted in Windows / Ctrl+Alt+M unmutes", "Muted"]);
        assert_eq!(crate::screens::words::words(&d.now, SystemTime::now(), &|_| String::new()).head, "Muted in Windows");
    }
}
