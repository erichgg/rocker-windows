//! The real thread and the real keeper of the microphones with fixture devices and shortcuts.

use std::time::{Duration, Instant};

use super::*;
use crate::Mics;
use crate::made::{Made, World, mic};

fn until(what: &str, is: impl Fn() -> bool) {
    let from = Instant::now();
    while !is() {
        assert!(from.elapsed() < Duration::from_secs(5), "never: {what}");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn one_press_mutes_every_microphone_and_the_next_unmutes_them() {
    let home = std::env::temp_dir().join(format!("desk-mic-join-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("mic-extras.txt"), "shortcut: Ctrl+Alt+Shift+F23\nsign: off\nsound: off\n").unwrap();
    let made = Made::new(World { mics: vec![mic("desk"), mic("headset")], ..Default::default() });
    let log: Log = Arc::new(|_: &str| {});
    // Each needs the other: one says what changed, and the other what to do about it.
    let mics: Arc<Mutex<Option<Mics>>> = Default::default();
    let to = mics.clone();
    let extras = Extras::start_in(log.clone(), &home, true, move |on| to.lock().unwrap().iter().for_each(|m| m.mute_all(on))).unwrap();
    let extras = Arc::new(extras);
    let (tell, read) = (extras.clone(), Arc::new(Mutex::new(Now::default())));
    let kept = read.clone();
    *mics.lock().unwrap() = Some(Mics::start_made(made.clone(), log, false, move |now| {
        tell.changed(&now);
        *kept.lock().unwrap() = now;
    }));
    let all = |muted: bool| made.get().mics.iter().all(|m| m.muted == Some(muted));
    until("the first look", || read.lock().unwrap().mics.len() == 2);
    assert!(all(false) && made.get().writes.is_empty(), "starting changes nothing");
    for muted in [true, false, true] {
        extras.press_made();
        until("every microphone follows", || all(muted) && read.lock().unwrap().all_muted() == muted);
        thread::sleep(Duration::from_millis(20)); // so it's been told
    }
    assert_eq!(made.get().writes.len(), 6, "each one once for each press");
    drop(mics.lock().unwrap().take());
    drop(extras);
    assert!(all(true), "closing the app never unmutes");
    let _ = std::fs::remove_dir_all(&home);
}

/// What the app runs, with a way to press the shortcut.
struct Pressable(Joined, Arc<Mutex<u32>>);

impl crate::screens::Extras for Pressable {
    fn start(&mut self, mic: crate::screens::Handle) {
        self.0.start(mic);
        *self.1.lock().unwrap() = self.0.extras.as_ref().expect("started").inner.number;
    }
    fn keys(&self) -> String {
        self.0.keys()
    }
    fn changed(&mut self, was: &Now, now: &Now) {
        self.0.changed(was, now);
    }
    fn switches(&self) -> Vec<crate::screens::Switch> {
        self.0.switches()
    }
    fn flip(&mut self, id: &str) {
        self.0.flip(id);
    }
}

#[test]
fn a_press_goes_through_the_icon_to_the_microphones_and_back() {
    let home = std::env::temp_dir().join(format!("desk-mic-whole-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("mic-extras.txt"), "shortcut: Ctrl+Alt+Shift+F22\nsign: off\nsound: off\n").unwrap();
    let made = Made::new(World { mics: vec![mic("desk"), mic("headset")], ..Default::default() });
    let lines = Arc::new(Mutex::new(Vec::new()));
    let heard = lines.clone();
    let (log, number): (Log, _) = (Arc::new(move |line: &str| heard.lock().unwrap().push(line.to_owned())), Arc::new(Mutex::new(0)));
    let extras = Box::new(Pressable(Joined::new(log.clone(), &home), number.clone()));
    let screens = crate::screens::Screens::start_made(made.clone(), log, &home, Some(extras));
    let shows = |what: &str| made.get().said.last().is_some_and(|s| s.starts_with(what));
    until("the icon is up", || *number.lock().unwrap() != 0 && shows("On"));
    until("the fixture shortcut was taken", || lines.lock().unwrap().iter().any(|line| line.starts_with("would take the shortcut ")));
    let press = || hands::press_made(*number.lock().unwrap());
    press();
    until("the icon says muted", || shows("Muted"));
    // Muted with the shortcut and unmuted on the panel, and the next press still does the right one.
    screens.handle().toggle();
    until("the panel unmutes", || shows("On"));
    thread::sleep(Duration::from_millis(30));
    press();
    until("and a press mutes again", || shows("Muted") && made.get().mics.iter().all(|m| m.muted == Some(true)));
    drop(screens);
    let _ = std::fs::remove_dir_all(&home);
}
