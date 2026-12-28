//! The icon and the row on made-up microphones. No window is ever shown here.

use std::sync::{Arc, Mutex};

use super::*;
use crate::Mic;
use crate::made::mic;

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let at = std::env::temp_dir().join(format!("desk-mic-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&at).unwrap();
        Folder(at)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn quiet() -> Log {
    Arc::new(|_: &str| {})
}

fn until(what: &str, is: impl Fn() -> bool) {
    let from = Instant::now();
    while !is() {
        assert!(from.elapsed() < Duration::from_secs(5), "never happened: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn says(made: &Made) -> String {
    made.get().said.last().cloned().unwrap_or_default()
}

#[derive(Default)]
struct Noted {
    handle: Option<Handle>,
    news: Vec<(bool, bool)>,
    on: bool,
    close_talk_key: bool,
}

struct Extra(Arc<Mutex<Noted>>);

impl Drop for Extra {
    fn drop(&mut self) {
        let n = self.0.lock().unwrap();
        if n.close_talk_key {
            // Same path as Hands::end when the talk key is still held.
            n.handle.unwrap().mute_all(true);
        }
    }
}

#[test]
fn closing_the_icon_finishes_the_talk_keys_last_mute() {
    let (made, home) = (Made::new(World::usual()), Folder::new("close-talk"));
    let keys = Extra(Arc::new(Mutex::new(Noted { close_talk_key: true, ..Default::default() })));
    let screens = Screens::start_made(made.clone(), quiet(), &home.0, Some(Box::new(keys)));
    until("open to talk", || says(&made).starts_with("Live"));
    drop(screens);
    assert_eq!(made.get().mics[0].muted, Some(true));
    assert!(left_muted(&home.0));
}

#[test]
fn a_lost_notification_cannot_leave_the_icon_muted_forever() {
    let (made, home) = (Made::new(World::usual()), Folder::new("missed-news"));
    let screens = Screens::start_made(made.clone(), quiet(), &home.0, None);
    screens.handle().mute_all(true);
    until("muted", || says(&made).starts_with("Muted"));
    made.get().mics.push(mic("late"));
    until("new mic caught without a message", || made.get().mics[1].muted == Some(true));
    made.get().mics[0].muted = Some(false);
    until("external unmute caught without a message", || says(&made).starts_with("Live Something unmuted"));
    assert_eq!(made.get().mics[0].muted, Some(false), "leave an external change alone");
}

impl Extras for Extra {
    fn start(&mut self, mic: Handle) {
        self.0.lock().unwrap().handle = Some(mic);
    }
    fn keys(&self) -> String {
        "Ctrl+Alt+M".into()
    }
    fn changed(&mut self, was: &Now, now: &Now) {
        self.0.lock().unwrap().news.push((was.all_muted(), now.all_muted()));
    }
    fn switches(&self) -> Vec<Switch> {
        vec![Switch { id: "sound".into(), text: "Make a sound".into(), on: self.0.lock().unwrap().on }]
    }
    fn flip(&mut self, id: &str) {
        assert_eq!(id, "sound");
        let mut n = self.0.lock().unwrap();
        n.on = !n.on;
    }
}

#[test]
fn the_icon_follows_every_change() {
    let (made, home, noted) = (Made::new(World::usual()), Folder::new("icon"), Arc::new(Mutex::new(Noted::default())));
    let screens = Screens::start_made(made.clone(), quiet(), &home.0, Some(Box::new(Extra(noted.clone()))));
    let mic = screens.handle();
    until("the icon shows who's listening", || says(&made) == "Live 1 app is listening\nRecorder");
    assert!(made.get().writes.is_empty(), "starting changes nothing");

    mic.toggle();
    until("a press mutes", || says(&made) == "Muted Muted everywhere\nApps get silence until you unmute");
    assert!(left_muted(&home.0));

    made.get().mics[0].muted = Some(false);
    mic.look();
    until("an unmute by something else shows", || says(&made).starts_with("Live Something unmuted your mic"));
    assert!(left_muted(&home.0), "he still wants it muted");
    mic.toggle();
    until("the next press mutes again", || says(&made).starts_with("Muted"));
    mic.toggle();
    until("and the one after that unmutes", || says(&made).starts_with("Live 1 app"));
    assert!(!left_muted(&home.0));

    made.get().uses.clear();
    mic.look();
    until("nobody's listening", || says(&made) == "On Nobody's listening\nRealtek mic is on");

    mic.flip(0);
    until("an extra's switch goes to the extras", || noted.lock().unwrap().on);
    mic.flip(1);
    until("ours is after theirs", || !Saved::read(&home.0).keep);
    let n = noted.lock().unwrap();
    assert_eq!(n.handle, Some(mic));
    assert_eq!(n.news[0], (false, false), "the first time, both are what there is");
    assert!(n.news.contains(&(false, true)) && n.news.contains(&(true, false)));
    drop(n);
    drop(screens);
    mic.toggle();
    assert!(made.get().mics[0].muted == Some(false), "closing it changes nothing, and a late press goes nowhere");
}

#[test]
fn muted_stays_muted_through_a_new_version_and_a_restart() {
    let home = Folder::new("again");
    for (keep, started, stays) in [(true, 0, true), (false, saved::started(), true), (false, 1, false)] {
        // Windows keeps the mute itself, so that's how the microphones are found.
        let made = Made::new(World { mics: vec![Mic { muted: Some(true), ..mic("a") }], ..World::usual() });
        std::fs::write(home.0.join("mic-muted.txt"), format!("muted yes\nkeep {}\nstarted {started}\n", if keep { "yes" } else { "no" })).unwrap();
        let screens = Screens::start_made(made.clone(), quiet(), &home.0, None);
        until("it settles", || says(&made).starts_with(if stays { "Muted" } else { "Live" }));
        drop(screens);
        assert_eq!(made.get().mics[0].muted, Some(stays));
    }
}

#[test]
fn letting_go_unmutes_only_what_we_muted() {
    let home = Folder::new("go");
    let world = || Made::new(World { mics: ["a", "b"].map(|id| Mic { muted: Some(true), ..mic(id) }).to_vec(), ..World::usual() });
    let go = |made: &Made| let_go_of(&home.0, |say| Mics::start_made(made.clone(), quiet(), false, say));
    let made = world();
    go(&made).unwrap();
    assert!(made.get().writes.is_empty(), "we never muted them");
    Saved { muted: true, keep: false, started: 0 }.write(&home.0).unwrap();
    go(&made).unwrap();
    assert!(made.get().mics.iter().all(|m| m.muted == Some(false)) && !left_muted(&home.0) && !Saved::read(&home.0).keep);

    let made = world();
    made.get().stubborn.push("b".into());
    Saved { muted: true, keep: true, started: 0 }.write(&home.0).unwrap();
    assert!(go(&made).is_err() && left_muted(&home.0), "one that won't unmute is said, and not forgotten");
}

#[test]
fn the_row_says_what_the_icon_says() {
    let (home, heard) = (Folder::new("row"), Arc::new(Mutex::new(vec![])));
    let (made, say) = (Made::new(World::usual()), heard.clone());
    let row = Row::start_made(made.clone(), quiet(), &home.0, move |w| say.lock().unwrap().push(w));
    let last = || heard.lock().unwrap().last().map(|w: &Words| (w.head.clone(), w.muted)).unwrap_or_default();
    until("it says what there is", || last() == ("1 app is listening".into(), false));
    Saved { muted: true, keep: true, started: 0 }.write(&home.0).unwrap();
    until("it follows the icon's program", || last() == ("Muted everywhere".into(), true));
    assert!(made.get().writes.is_empty(), "it never mutes anything itself");
    drop(row);
}

#[test]
fn the_clock_is_this_pcs() {
    let text = clock(SystemTime::now());
    let (h, m) = text.split_once(':').unwrap();
    assert!(h.parse::<u32>().unwrap() < 24 && m.len() == 2 && m.parse::<u32>().unwrap() < 60, "{text}");
}
