use super::*;
use std::fs;

struct Log;
impl desk_clipboard::Host for Log {
    fn log(&self, _: &str) {}
}

fn ask(action: &str, arg: &str, serial: u64) -> Ask {
    Ask { tab: HISTORY, size: [1080., 615., 14., 1.], action: action.into(), arg: arg.into(), n: 0, steps: 1, cards: false, shown: serial - 1, serial, sent: Some(0), frame: None }
}

impl desk_search::Host for Log {
    fn log(&self, _: &str) {}
    fn things(&self) -> Vec<desk_search::Thing> { vec![] }
    fn run(&self, _: &str) -> Result<(), String> { Err("Disabled in this test".into()) }
    fn memory(&self) -> Option<desk_search::Memory> { None }
}

#[test]
fn a_fast_turn_of_the_wheel_keeps_all_its_steps() {
    for by in [-5, -1, 1, 5] {
        let (action, steps) = Ask::way(by);
        assert_eq!(Ask { steps, ..ask(action, "", 1) }.movement(), Some(by));
    }
}

#[test]
fn enter_after_typing_uses_the_new_query_even_before_paint() {
    crate::stand_ins();
    let root = std::env::temp_dir().join(format!("rocker-picker-enter-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let fixture = crate::helpers::search_fixture::start(root.clone(), Arc::new(Log));
    let core = fixture.core().clone();
    core.refresh_now();
    let find = |action, arg, serial| Ask { tab: FIND, ..ask(action, arg, serial) };
    let opened = find("open", "", 1);
    let mut picker = Picker::open(Sources { search: Some(core.clone()), clips: None }, &opened).unwrap();
    picker.answer(&opened, 0).unwrap();
    picker.answer(&find("edit", "sketchbook", 2), 1).unwrap();
    picker.answer(&Ask { shown: 1, ..find("key", "run", 3) }, 2).unwrap();
    if let Picker::Search(ui, ..) = &mut picker { ui.after_reply(|| {}); }
    let marker = root.join("opened-sketchbook");
    for _ in 0..100 {
        if marker.exists() { break; }
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(picker);
    core.watch.end();
    let ran = marker.exists();
    fs::remove_dir_all(root).unwrap();
    assert!(ran, "Enter was refused or opened something else");
}

#[test]
fn refresh_keeps_the_click_on_the_visible_copy_even_if_it_moves() {
    let root = std::env::temp_dir().join(format!("rocker-picker-refresh-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let fixture = crate::helpers::search_fixture::history(&root, Arc::new(Log));
    let keeper = &fixture.core().keeper;
    let opened = ask("open", "", 1);
    let mut picker = Picker::open(Sources { search: None, clips: Some(fixture.core().clone()) }, &opened).unwrap();
    picker.answer(&opened, 0).unwrap();
    picker.answer(&ask("refresh", "", 2), 1).unwrap();
    picker.answer(&Ask { shown: 1, ..ask("do", "copy", 3) }, 2).unwrap();
    let put = root.join("put.txt");
    assert_eq!(fs::read_to_string(&put).unwrap(), "rich");
    let paint = keeper.read().unwrap().into_iter().find(|(_, _, h)| h.text == "Paint samples").unwrap().0;
    keeper.with(|s| s.pin(paint, true, keeper.now())).unwrap();
    picker.answer(&ask("refresh", "", 4), 3).unwrap();
    picker.answer(&Ask { shown: 3, n: 1, ..ask("pick", "", 5) }, 4).unwrap();
    picker.answer(&Ask { shown: 3, ..ask("do", "copy", 6) }, 5).unwrap();
    assert_eq!(fs::read_to_string(&put).unwrap(), "paint");
    keeper.with(|s| s.forget(paint)).unwrap();
    picker.answer(&ask("refresh", "", 7), 6).unwrap();
    picker.answer(&Ask { shown: 6, ..ask("do", "forget", 8) }, 7).unwrap();
    picker.answer(&Ask { shown: 6, n: 1, ..ask("clear", "", 9) }, 8).unwrap();
    assert_eq!(keeper.read().unwrap().len(), 2, "a replacement was deleted");
    drop(picker);
    keeper.stop();
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn stale_shortcut_cannot_paste_after_page_forget_clear_or_expiry() {
    use desk_clipboard::{board::{Copied, What}, keep::DAY};
    for case in ["forget", "clear", "expire"] {
        let root = std::env::temp_dir().join(format!("rocker-stale-{case}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let fixture = crate::helpers::search_fixture::history(&root, Arc::new(Log));
        let keeper = &fixture.core().keeper;
        let mut stale = clip::Ui::embedded(fixture.core().clone(), ask("open", "", 1).shape());
        let mut page = clip::Ui::embedded(fixture.core().clone(), ask("open", "", 1).shape());
        match case {
            "forget" => page.input("do", "forget", 0),
            "clear" => page.input("clear", "", 1),
            _ => {
                keeper.copied(Copied {
                    what: What::Text { text: "Old sample".into(), rich: [None, None] },
                    when: keeper.now() - 2 * DAY, from: None,
                });
                keeper.finish();
                stale.input("refresh", "", 0);
                stale.input("edit", "old sample", 0);
                // Simulate a missed expiry alarm. The record is still on disk.
                keeper.change(|s| s.keep = 1);
            }
        }
        let item = stale.current().unwrap();
        assert!(keeper.back(item.id, &item.head).is_err(), "restored cached text after {case}");
        stale.paste();
        assert!(!root.join("put.txt").exists() && !root.join("paste.txt").exists(), "{case}");
        keeper.stop();
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn copies_only_what_was_shown_without_a_paste_target() {
    let root = std::env::temp_dir().join(format!("rocker-picker-page-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let fixture = crate::helpers::search_fixture::history(&root, Arc::new(Log));
    // Put a synthetic password field and a manager copy through the same
    // privacy checks as a copy notification. Neither may reach a page frame.
    use desk_clipboard::board::{self, Board, Raw, Source, Taken, Why};
    struct Excluded(bool);
    impl Board for Excluded {
        fn has(&self, _: &str) -> bool { false }
        fn number(&self, _: &str) -> Option<u32> { None }
        fn source(&self) -> Source {
            Source { owner: self.0.then(|| "KeePass.exe".into()), ..Default::default() }
        }
        fn page(&self) -> Option<String> { None }
        fn files(&self) -> Option<Vec<std::path::PathBuf>> { None }
        fn text(&self) -> Option<String> {
            assert!(!self.0, "manager contents were requested");
            Some(format!("password={}", "0".repeat(8)))
        }
        fn picture(&self) -> Option<Raw> { None }
        fn rich(&self) -> [Option<Vec<u8>>; 2] { panic!("excluded rich contents were requested") }
    }
    for (manager, reason) in [(false, Why::Secret), (true, Why::Private)] {
        match board::take(&Excluded(manager), desk_clipboard::win::now()) {
            Taken::Skip(why) => assert_eq!(why, reason),
            _ => panic!("excluded data reached history"),
        }
    }
    let opened = ask("open", "", 1);
    let mut picker = Picker::open(Sources { search: None, clips: Some(fixture.core().clone()) }, &opened).unwrap();
    assert!(!picker.answer(&opened, 0).unwrap().is_empty());
    let put = root.join("put.txt");
    let pasted = root.join("paste.txt");
    picker.answer(&ask("do", "copy", 2), 1).unwrap();
    assert_eq!(fs::read_to_string(&put).unwrap(), "rich");
    picker.answer(&ask("do", "plain", 3), 2).unwrap();
    assert_eq!(fs::read_to_string(&put).unwrap(), "plain");

    // A stale click when another row now occupies its position.
    picker.answer(&ask("edit", "paint", 4), 3).unwrap();
    picker.answer(&ask("do", "copy", 4), 4).unwrap();
    assert_eq!(fs::read_to_string(&put).unwrap(), "plain");
    picker.answer(&ask("do", "copy", 6), 5).unwrap();
    assert_eq!(fs::read_to_string(&put).unwrap(), "paint");
    picker.answer(&ask("edit", "", 7), 6).unwrap();
    let mut select = ask("pick", "", 8);
    select.n = 2;
    picker.answer(&select, 7).unwrap();
    picker.answer(&Ask { shown: 7, ..ask("do", "copy", 9) }, 8).unwrap();
    assert_eq!(fs::read_to_string(&put).unwrap(), "picture");

    picker.answer(&ask("edit", "shelf", 9), 8).unwrap();
    picker.answer(&ask("do", "pin", 10), 9).unwrap();
    picker.answer(&ask("clear", "", 11), 10).unwrap();
    let rows = fixture.core().keeper.read().unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].1.pinned);
    fixture.wipe().unwrap();
    picker.answer(&ask("do", "copy", 12), 11).unwrap();
    assert_eq!(fs::read_to_string(&put).unwrap(), "picture", "deleted text mustn't come back");
    assert!(!pasted.exists());
    drop(picker);
    fixture.stop();
    drop(fixture);
    fs::remove_dir_all(root).unwrap();
}

/// An app that opens or closes elsewhere changes what its row does. A click on that row still means that app.
#[test]
fn a_click_on_an_app_still_works_after_it_opened_or_closed() {
    crate::stand_ins();
    for (before, expected) in [(false, "switched"), (true, "started")] {
        let root = std::env::temp_dir().join(format!("rocker-picker-app-{before}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let open = root.join("notebook-open");
        if before { fs::write(&open, "").unwrap(); }
        let fixture = crate::helpers::search_fixture::start(root.clone(), Arc::new(Log));
        let core = fixture.core().clone();
        core.refresh_now();
        core.look_at_windows();
        let find = |action, arg, serial| Ask { tab: FIND, ..ask(action, arg, serial) };
        let mut picker = Picker::open(Sources { search: Some(core.clone()), clips: None }, &find("open", "", 1)).unwrap();
        picker.answer(&find("open", "", 1), 0).unwrap();
        picker.answer(&find("edit", "notebook", 2), 1).unwrap();
        // Paint the row, then change the app behind it.
        picker.answer(&find("details", "", 3), 2).unwrap();
        if before { fs::remove_file(&open).unwrap(); } else { fs::write(&open, "").unwrap(); }
        core.look_at_windows();
        picker.answer(&find("refresh", "", 4), 3).unwrap();
        picker.answer(&Ask { shown: 3, ..find("pick", "", 5) }, 4).unwrap();
        picker.answer(&Ask { shown: 3, ..find("do", "run", 6) }, 5).unwrap();
        if let Picker::Search(ui, ..) = &mut picker { ui.after_reply(|| {}); }
        let marker = root.join("ran-notebook");
        for _ in 0..100 {
            if marker.exists() { break; }
            std::thread::sleep(Duration::from_millis(10));
        }
        let ran = fs::read_to_string(&marker).unwrap_or_default();
        drop(picker);
        core.watch.end();
        let _ = fs::remove_dir_all(root);
        assert_eq!(ran, expected, "open before: {before}");
    }
}

#[test]
fn an_open_row_rechecks_the_window_but_ignores_a_late_answer() {
    crate::stand_ins();
    let root = std::env::temp_dir().join(format!("rocker-picker-timeout-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let fixture = crate::helpers::search_fixture::start(root.clone(), Arc::new(Log));
    let core = fixture.core();
    core.refresh_now();
    let row = core.find("notebook").rows.remove(0);
    fs::write(root.join("notebook-open"), "").unwrap();
    let marker = root.join("ran-notebook");
    let _ = core.act(&row, desk_search::core::How::Enter);
    assert_eq!(fs::read_to_string(&marker).unwrap(), "switched");
    fs::remove_file(&marker).unwrap();
    fs::write(root.join("search-fixtures/slow-window-list"), "").unwrap();
    let start = std::time::Instant::now();
    // The stand-in records the action and always refuses to launch anything.
    let _ = core.act(&row, desk_search::core::How::Enter);
    assert_eq!(fs::read_to_string(&marker).unwrap(), "started");
    assert!(start.elapsed() < Duration::from_millis(650));
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(fs::read_to_string(&marker).unwrap(), "started");
    core.watch.end();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn second_open_explains_the_wait_without_replacing_the_first_action() {
    crate::stand_ins();
    let root = std::env::temp_dir().join(format!("rocker-picker-busy-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let fixture = crate::helpers::search_fixture::start(root.clone(), Arc::new(Log));
    let core = fixture.core().clone();
    core.refresh_now();
    let find = |action, arg, serial| Ask { tab: FIND, ..ask(action, arg, serial) };
    let opened = find("open", "", 1);
    let mut picker = Picker::open(Sources { search: Some(core.clone()), clips: None }, &opened).unwrap();
    picker.answer(&opened, 0).unwrap();
    picker.answer(&find("edit", "notebook", 2), 1).unwrap();
    picker.answer(&find("do", "run", 3), 2).unwrap();
    // Hold the first job before dispatch so this is independent of scheduling.
    picker.answer(&find("edit", "sketchbook", 4), 3).unwrap();
    for serial in [5, 6] {
        let frame = picker.answer(&find("do", "run", serial), serial - 1).unwrap();
        assert!(String::from_utf8_lossy(&frame).contains("Still working on Notebook"));
    }
    if let Picker::Search(ui, ..) = &mut picker { ui.after_reply(|| {}); }
    for _ in 0..100 {
        if root.join("ran-notebook").exists() { break; }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(root.join("ran-notebook").exists());
    assert!(!root.join("opened-sketchbook").exists());
    drop(picker);
    core.watch.end();
    let _ = fs::remove_dir_all(root);
}

/// Down, then Delete or Ctrl+P, before the window has drawn the move.
#[test]
fn a_key_after_an_arrow_acts_on_the_copy_the_arrow_reached() {
    for word in ["key-forget", "key-pin"] {
        for changed in [false, true] {
            let root = std::env::temp_dir().join(format!("rocker-picker-{word}-{changed}-{}", std::process::id()));
            fs::create_dir(&root).unwrap();
            let fixture = crate::helpers::search_fixture::history(&root, Arc::new(Log));
            let keeper = &fixture.core().keeper;
            let ids = || -> Vec<(u64, bool)> { keeper.read().unwrap().into_iter().map(|(id, state, _)| (id, state.pinned)).collect() };
            let id = |text: &str| keeper.read().unwrap().into_iter().find(|(_, _, h)| h.text == text).unwrap().0;
            let (first, second) = (id("Shelf dimensions"), id("Paint samples"));
            let opened = ask("open", "", 1);
            let mut picker = Picker::open(Sources { search: None, clips: Some(fixture.core().clone()) }, &opened).unwrap();
            picker.answer(&opened, 0).unwrap();
            picker.answer(&ask("details", "", 2), 1).unwrap();
            if changed {
                // The rows trade places, and he hasn't seen it.
                keeper.with(|s| s.pin(second, true, keeper.now())).unwrap();
                picker.answer(&Ask { shown: 1, ..ask("refresh", "", 3) }, 2).unwrap();
            }
            let before = ids();
            picker.answer(&Ask { shown: 1, ..ask("down", "", 4) }, 3).unwrap();
            picker.answer(&Ask { shown: 1, ..ask("do", word, 5) }, 4).unwrap();
            let after = ids();
            let has = |rows: &[(u64, bool)], id| rows.iter().find(|r| r.0 == id).copied();
            if changed {
                assert_eq!(before, after, "{word} acted on a list he hadn't seen");
            } else {
                assert_eq!(has(&after, first), has(&before, first), "{word} acted on the copy he had left");
                assert_eq!(has(&after, second), if word == "key-pin" { Some((second, true)) } else { None }, "{word}");
            }
            // Pinned from another window after the arrow, and he hasn't seen that either.
            if !changed && word.ends_with("forget") {
                picker.answer(&ask("refresh", "", 6), 5).unwrap();
                picker.answer(&Ask { shown: 5, ..ask("down", "", 7) }, 6).unwrap();
                let Picker::Clips(ui, _) = &picker else { unreachable!() };
                let third = ui.current().unwrap().id;
                assert_ne!(third, first);
                keeper.with(|s| s.pin(third, true, keeper.now())).unwrap();
                picker.answer(&Ask { shown: 5, ..ask("refresh", "", 8) }, 7).unwrap();
                picker.answer(&Ask { shown: 5, ..ask("do", word, 9) }, 8).unwrap();
                assert_eq!(has(&ids(), third), Some((third, true)), "{word} erased a copy that was pinned meanwhile");
                assert_eq!(has(&ids(), first), has(&before, first), "{word} erased another copy instead");
            }
            // The buttons mean the row on the screen, wherever the arrows have gone since.
            if !changed && word == "key-pin" {
                picker.answer(&ask("refresh", "", 6), 5).unwrap();
                picker.answer(&Ask { shown: 5, ..ask("down", "", 7) }, 6).unwrap();
                picker.answer(&Ask { shown: 5, ..ask("do", "forget", 8) }, 7).unwrap();
                assert!(!ids().iter().any(|r| r.0 == second), "the button missed the row on the screen");
                assert!(ids().iter().any(|r| r.0 == first), "the button acted on an unseen row");
            }
            drop(picker);
            keeper.stop();
            fs::remove_dir_all(root).unwrap();
        }
    }
}

/// The chosen copy goes before the window has drawn that, so another one is in its place.
#[test]
fn enter_never_copies_one_a_refresh_put_in_its_place() {
    for word in ["enter", "enter-plain"] {
        for (moved, escape) in [(false, false), (true, false), (false, true)] {
            let root = std::env::temp_dir().join(format!("rocker-picker-{word}-{moved}-{escape}-{}", std::process::id()));
            fs::create_dir(&root).unwrap();
            let fixture = crate::helpers::search_fixture::history(&root, Arc::new(Log));
            let keeper = &fixture.core().keeper;
            let put = root.join("put.txt");
            let opened = ask("open", "", 1);
            let mut picker = Picker::open(Sources { search: None, clips: Some(fixture.core().clone()) }, &opened).unwrap();
            let chosen = |picker: &Picker| {
                let Picker::Clips(ui, _) = picker else { unreachable!() };
                ui.current().unwrap().id
            };
            picker.answer(&opened, 0).unwrap();
            picker.answer(&Ask { shown: 1, ..ask("details", "", 2) }, 1).unwrap();
            let mut last = 2;
            if moved { picker.answer(&Ask { shown: 1, ..ask("down", "", 3) }, last).unwrap(); last = 3; }
            let was = chosen(&picker);
            keeper.with(|s| s.forget(was)).unwrap();
            picker.answer(&Ask { shown: 1, ..ask("refresh", "", 4) }, last).unwrap();
            last = 4;
            assert_ne!(chosen(&picker), was, "nothing took its place, so this shows nothing");
            // With nothing typed there's nothing for Escape to clear, so he still hasn't seen the new list.
            if escape { picker.answer(&Ask { shown: 1, ..ask("escape", "", 5) }, last).unwrap(); last = 5; }
            let frame = picker.answer(&Ask { shown: 1, ..ask("do", word, 6) }, last).unwrap();
            assert!(!put.exists(), "{word} copied one he hadn't seen, after an arrow: {moved}, after Escape: {escape}");
            assert!(String::from_utf8_lossy(&frame).contains("The list changed"), "it said nothing");
            // Once he's seen the new list, the same key works.
            let frame = picker.answer(&Ask { shown: 6, ..ask("do", word, 7) }, 6).unwrap();
            assert!(!String::from_utf8_lossy(&frame).contains("The list changed"), "{word} was refused for a copy he could see");
            // After the arrow it's a picture, and that has no plain words to copy.
            assert_eq!(put.exists(), !(moved && word == "enter-plain"), "{word}, after an arrow: {moved}");
            drop(picker);
            keeper.stop();
            fs::remove_dir_all(root).unwrap();
        }
    }
}

/// What he does himself never makes Enter wait for a drawing: opening the page, typing, clearing it, and the arrows.
#[test]
fn enter_right_after_his_own_keys_copies_what_they_reached() {
    for keys in [&["enter"][..], &["down", "enter"], &["paint", "enter"], &["paint", "down", "up", "enter"], &["paint", "escape", "down", "enter"], &["down", "escape", "enter"]] {
        let root = std::env::temp_dir().join(format!("rocker-picker-own-{}-{}", keys.join("-"), std::process::id()));
        fs::create_dir(&root).unwrap();
        let fixture = crate::helpers::search_fixture::history(&root, Arc::new(Log));
        let opened = ask("open", "", 1);
        let mut picker = Picker::open(Sources { search: None, clips: Some(fixture.core().clone()) }, &opened).unwrap();
        picker.answer(&opened, 0).unwrap();
        for (serial, key) in (2..).zip(keys) {
            let next = match *key {
                "enter" => ask("do", "enter", serial),
                "down" | "up" | "escape" => ask(key, "", serial),
                words => ask("edit", words, serial),
            };
            picker.answer(&Ask { shown: 0, ..next }, serial - 1).unwrap();
        }
        // The newest copy is the shelf's, and every other way here ends on the paint.
        let put = fs::read_to_string(root.join("put.txt")).unwrap_or_else(|_| panic!("Enter was refused after {keys:?}"));
        assert_eq!(put, if keys == ["enter"] { "rich" } else { "paint" }, "{keys:?}");
        drop(picker);
        fixture.core().keeper.stop();
        fs::remove_dir_all(root).unwrap();
    }
}

/// The first row is pinned from another window, so nothing moves, and he goes back up to it.
#[test]
fn delete_spares_a_copy_pinned_before_he_saw_it() {
    for read_again in [false, true] {
        let root = std::env::temp_dir().join(format!("rocker-picker-spared-{read_again}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let fixture = crate::helpers::search_fixture::history(&root, Arc::new(Log));
        let keeper = &fixture.core().keeper;
        let opened = ask("open", "", 1);
        let mut picker = Picker::open(Sources { search: None, clips: Some(fixture.core().clone()) }, &opened).unwrap();
        picker.answer(&opened, 0).unwrap();
        let first = {
            let Picker::Clips(ui, _) = &picker else { unreachable!() };
            ui.current().unwrap().id
        };
        picker.answer(&Ask { shown: 1, ..ask("down", "", 2) }, 1).unwrap();
        picker.answer(&Ask { shown: 2, ..ask("details", "", 3) }, 2).unwrap();
        let pinned = || keeper.read().unwrap().into_iter().find(|(id, ..)| *id == first).map(|(_, state, _)| state.pinned);
        assert_eq!(pinned(), Some(false));
        keeper.with(|s| s.pin(first, true, keeper.now())).unwrap();
        if read_again { picker.answer(&Ask { shown: 3, ..ask("refresh", "", 4) }, 3).unwrap(); }
        picker.answer(&Ask { shown: 3, ..ask("up", "", 5) }, if read_again { 4 } else { 3 }).unwrap();
        {
            let Picker::Clips(ui, _) = &picker else { unreachable!() };
            assert_eq!(ui.current().unwrap().id, first, "the arrow went somewhere else");
        }
        picker.answer(&Ask { shown: 3, ..ask("do", "key-forget", 6) }, 5).unwrap();
        assert_eq!(pinned(), Some(true), "Delete erased a pinned copy, read again: {read_again}");
        drop(picker);
        keeper.stop();
        fs::remove_dir_all(root).unwrap();
    }
}

/// Two presses on one row are matched by its ID, so its words can change between them.
#[test]
fn an_app_keeps_its_id_when_its_word_changes() {
    crate::stand_ins();
    let root = std::env::temp_dir().join(format!("rocker-picker-app-id-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let fixture = crate::helpers::search_fixture::start(root.clone(), Arc::new(Log));
    let core = fixture.core().clone();
    core.refresh_now();
    core.look_at_windows();
    let find = |action, arg, serial| Ask { tab: FIND, ..ask(action, arg, serial) };
    let mut picker = Picker::open(Sources { search: Some(core.clone()), clips: None }, &find("open", "", 1)).unwrap();
    let before = frame::search_ids(&picker.answer(&find("open", "", 1), 0).unwrap());
    fs::write(root.join("notebook-open"), "").unwrap();
    core.look_at_windows();
    let after = frame::search_ids(&picker.answer(&find("refresh", "", 2), 1).unwrap());
    drop(picker);
    core.watch.end();
    let _ = fs::remove_dir_all(root);
    let notebook = |rows: &[(String, String, i32)]| rows.iter().find(|r| r.0 == "Notebook").cloned().unwrap();
    let (was, now) = (notebook(&before), notebook(&after));
    assert_ne!(was.1, now.1, "its word didn't change, so this shows nothing");
    assert_eq!(was.2, now.2);
    let mut ids: Vec<_> = after.iter().map(|r| r.2).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), after.len(), "two rows share an ID: {after:?}");
}

/// Two copies can have the same words. A second press mustn't open the other one.
#[test]
fn copies_with_the_same_words_have_their_own_ids() {
    let root = std::env::temp_dir().join(format!("rocker-picker-copy-id-{}", std::process::id()));
    let folder = root.join("history");
    fs::create_dir_all(&folder).unwrap();
    fs::write(root.join("two-pictures"), "").unwrap();
    let fixture = crate::helpers::search_fixture::history(&folder, Arc::new(Log));
    let keeper = &fixture.core().keeper;
    let opened = ask("open", "", 1);
    let mut picker = Picker::open(Sources { search: None, clips: Some(fixture.core().clone()) }, &opened).unwrap();
    let before = frame::clip_ids(&picker.answer(&opened, 0).unwrap());
    let paint = keeper.read().unwrap().into_iter().find(|(_, _, h)| h.text == "Paint samples").unwrap().0;
    keeper.with(|s| s.pin(paint, true, keeper.now())).unwrap();
    let after = frame::clip_ids(&picker.answer(&ask("refresh", "", 2), 1).unwrap());
    drop(picker);
    keeper.stop();
    let _ = fs::remove_dir_all(root);
    let pictures: Vec<_> = before.iter().filter(|r| r.0.starts_with("Picture")).collect();
    assert_eq!(pictures.len(), 2);
    assert_eq!(pictures[0].0, pictures[1].0);
    assert_ne!(pictures[0].2, pictures[1].2);
    let find = |rows: &[(String, bool, i32)]| rows.iter().find(|r| r.0 == "Paint samples").cloned().unwrap();
    let (was, now) = (find(&before), find(&after));
    assert!(!was.1 && now.1);
    assert_eq!(was.2, now.2, "pinning a copy made it another one");
}
