//! On made-up microphones. Nothing here touches a real one.

use std::sync::{Arc, Mutex};

use super::*;
use crate::Hears;
use crate::made::{Made, World, mic, using, who};

fn start(world: World, mute_all: bool) -> (Keeper<Made>, Made, Arc<Mutex<Vec<String>>>) {
    let world = Made::new(world);
    let lines = Arc::new(Mutex::new(vec![]));
    let to = lines.clone();
    let log: Log = Arc::new(move |line: &str| to.lock().unwrap().push(line.to_string()));
    (Keeper::new(world.clone(), log, Record::nowhere(), mute_all), world, lines)
}

#[test]
fn an_unnamed_listener_still_has_a_label() {
    let (mut k, ..) = start(World { uses: vec![using("  ", "a", true)], ..World::usual() }, false);
    assert_eq!(k.now().apps[0].name, "A program Windows won't name");
}

#[test]
fn starting_without_mute_all_changes_nothing() {
    let muted = Mic { muted: Some(true), ..mic("b") };
    let (mut k, w, _) = start(World { mics: vec![mic("a"), muted], ..Default::default() }, false);
    k.look();
    let now = k.now();
    assert_eq!((now.mics[0].muted, now.mics[1].muted), (Some(false), Some(true)));
    assert!(w.get().writes.is_empty());
    assert!(!now.all_muted());
}

#[test]
fn mute_all_mutes_every_one_and_unmute_all_unmutes_every_one() {
    let (mut k, w, _) = start(World { mics: vec![mic("a"), mic("b")], ..Default::default() }, false);
    k.hear(Msg::MuteAll(true));
    assert!(k.now().all_muted());
    k.hear(Msg::MuteAll(false));
    assert!(k.now().mics.iter().all(|m| m.muted == Some(false) && m.undone.is_none()));
    assert_eq!(w.get().writes.len(), 4);
}

#[test]
fn it_is_remembered_through_a_restart() {
    let (mut k, ..) = start(World { mics: vec![mic("a")], ..Default::default() }, true);
    assert!(k.now().all_muted() && k.now().mute_all);
}

#[test]
fn a_microphone_plugged_in_later_starts_muted_only_while_mute_all_is_on() {
    let (mut k, w, _) = start(World { mics: vec![mic("a")], ..Default::default() }, true);
    w.get().mics.push(mic("headset"));
    k.hear(Msg::Look);
    assert!(k.now().all_muted());
    k.hear(Msg::MuteAll(false));
    w.get().mics.push(mic("webcam"));
    k.hear(Msg::Look);
    assert_eq!(k.now().mics[2].muted, Some(false));
}

#[test]
fn an_unmute_by_something_else_shows_at_once_and_is_not_fought() {
    let (mut k, w, lines) = start(World { mics: vec![mic("a")], ..Default::default() }, true);
    w.get().mics[0].muted = Some(false);
    k.hear(Msg::Mute { mic: "a".into(), on: false, ours: false });
    k.hear(Msg::Look);
    let now = k.now();
    assert!(!now.all_muted() && now.mute_all && now.mics[0].undone.is_some());
    assert_eq!(w.get().writes.len(), 1, "only the first mute");
    assert_eq!(lines.lock().unwrap().len(), 1);
    // He presses it again.
    k.hear(Msg::MuteAll(true));
    assert!(k.now().all_muted() && k.now().mics[0].undone.is_none());
}

#[test]
fn an_unmute_that_lasted_a_moment_still_shows() {
    let (mut k, ..) = start(World { mics: vec![mic("a")], ..Default::default() }, true);
    k.hear(Msg::Mute { mic: "a".into(), on: false, ours: false });
    k.hear(Msg::Mute { mic: "a".into(), on: true, ours: false });
    let now = k.now();
    assert!(now.all_muted() && now.mics[0].undone.is_some());
}

#[test]
fn an_unmute_that_windows_never_mentioned_still_shows() {
    let (mut k, w, _) = start(World { mics: vec![mic("a")], ..Default::default() }, true);
    w.get().mics[0].muted = Some(false);
    assert!(k.now().mics[0].undone.is_some());
}

#[test]
fn one_that_wont_mute_is_never_called_muted() {
    let (mut k, w, _) = start(World { mics: vec![mic("a"), mic("b")], stubborn: vec!["b".into()], ..Default::default() }, true);
    let now = k.now();
    assert!(!now.all_muted() && now.wrong.is_some() && k.trouble());
    assert!(now.mics[1].undone.is_none(), "nobody undid it");
    // It's tried again, and comes round.
    w.get().stubborn.clear();
    k.look();
    assert!(k.now().all_muted() && !k.trouble());
}

#[test]
fn nothing_is_promised_while_something_cant_be_read() {
    let (mut k, w, _) = start(World { mics: vec![mic("a")], unread: 1, ..Default::default() }, true);
    assert!(!k.now().all_muted() && k.trouble());
    w.get().unread = 0;
    w.get().down = true;
    k.look();
    let now = k.now();
    assert!(!now.all_muted() && now.wrong.is_some() && now.mics.is_empty(), "no answer isn't the same as no microphones");
    w.get().down = false;
    k.look();
    assert!(k.now().all_muted());
}

#[test]
fn one_line_for_each_app() {
    let uses = vec![using("Discord", "a", false), using("Discord", "b", true), using("Discord", "a", true), using("Claude", "a", false)];
    let (mut k, ..) = start(World { mics: vec![mic("a"), mic("b")], uses, ..Default::default() }, false);
    let now = k.now();
    let all: Vec<_> = now.apps.iter().map(|a| (a.name.as_str(), a.state, a.on.len())).collect();
    assert_eq!(all, [("Discord", State::Listening, 2), ("Claude", State::Open, 1)]);
}

#[test]
fn an_app_that_closes_its_microphone_says_closed_until_it_quits() {
    let world = World { mics: vec![mic("a")], uses: vec![using("Discord", "a", true)], ..Default::default() };
    let (mut k, w, _) = start(world, false);
    assert_eq!(k.now().apps[0].state, State::Listening);
    w.get().uses.clear();
    k.hear(Msg::State);
    let now = k.now();
    assert_eq!(now.apps[0].state, State::Closed);
    assert_eq!(now.hears(&now.apps[0]), Hears::No);
    k.look();
    assert!(k.now().apps.is_empty(), "it isn't running any more");
}

#[test]
fn it_only_says_how_long_when_it_saw_the_start() {
    let (mut k, w, _) = start(World { mics: vec![mic("a")], uses: vec![using("Discord", "a", true)], ..Default::default() }, false);
    assert!(k.now().apps[0].since.is_none(), "it was listening already");
    w.get().uses.push(using("Claude", "a", true));
    let first = k.now().apps[0].since;
    assert!(first.is_some());
    std::thread::sleep(Duration::from_millis(5));
    assert_eq!(k.now().apps[0].since, first, "it stays the moment it started");
    w.get().uses.remove(0);
    k.now();
    w.get().uses.push(using("Discord", "a", true));
    assert!(k.now().apps[1].since.is_some(), "this time it was seen starting");
}

#[test]
fn an_app_that_never_used_one_isnt_listed() {
    let (mut k, ..) = start(World { mics: vec![mic("a")], running: vec![who("Notepad")], ..Default::default() }, false);
    assert!(k.now().apps.is_empty());
}

#[test]
fn silence_is_only_promised_when_its_known() {
    let soft = Mic { mutes_itself: Some(false), ..mic("soft") };
    let uses = vec![using("Hard", "hard", true), using("Soft", "soft", true), using("Both", "hard", true), using("Both", "soft", true), using("Lost", "gone", true)];
    let (mut k, w, _) = start(World { mics: vec![mic("hard"), soft], uses, ..Default::default() }, true);
    let says = |now: &Now, name: &str| now.hears(now.apps.iter().find(|a| a.name == name).unwrap());
    let now = k.now();
    assert_eq!(says(&now, "Hard"), Hears::Silence);
    assert_eq!(says(&now, "Soft"), Hears::ProbablySilence);
    assert_eq!(says(&now, "Both"), Hears::ProbablySilence);
    assert_eq!(says(&now, "Lost"), Hears::Yes, "a microphone that can't be seen counts as live");
    w.get().mics[0].muted = Some(false);
    assert_eq!(says(&k.now(), "Hard"), Hears::Yes);
    w.get().mics[0].muted = None;
    assert_eq!(says(&k.now(), "Hard"), Hears::Yes);
}
