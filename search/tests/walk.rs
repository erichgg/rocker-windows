//! What he'd do with it, by keyboard only, with the real window drawn into memory. One test, because the window
//! toolkit belongs to one thread.

#[path = "../src/bin/try_search/made.rs"]
mod made;
#[path = "../src/bin/try_search/off.rs"]
mod off;

use std::fs;

use desk_search::act::Deed;
use desk_search::window;
use made::World;
use slint::platform::Key;

// Success closes the window. Refusal must leave the same query and row ready to edit.
fn actions_keep_the_keyboard() {
    use desk_search::find::Kind;
    let world = World::new();
    world.put(r"Workshop\café.txt", "notes");
    world.put(r"Workshop\logo.ai", "drawing");
    *world.doer.titles.lock().unwrap() = vec![(701, "Juniper notes".into()), (702, "Juniper notes".into())];
    let search = world.search();
    let open = || off::open(&search, off::screen([1240, 640], 1.0));
    let s = open();
    s.typing("compare");
    s.key(Key::DownArrow);
    let picked = s.ui(|ui| ui.current().unwrap().key.clone());
    s.key(Key::Return);
    assert!(!s.is_open());
    window::close();

    *world.doer.refuse.lock().unwrap() = Some("Cancelled".into());
    for (text, down, kind, action) in [
        ("compare", 0, Kind::File, "open"),
        ("cafe", 0, Kind::File, "show"),
        ("cafe", 0, Kind::File, "copy"),
        ("firefox", 0, Kind::App, "admin"),
        ("logo.ai", 1, Kind::Direct, "open"),
        ("https://example.org", 0, Kind::Direct, "open"),
        (r"D:\Drafts\notes.txt", 0, Kind::Direct, "open"),
        ("logo.ai", 2, Kind::Web, "open"),
        ("juniper", 1, Kind::Window, "open"),
    ] {
        let s = open();
        s.typing(text);
        for _ in 0..down { s.key(Key::DownArrow); }
        let chosen = || s.ui(|ui| (ui.win.get_chosen(), ui.current().unwrap().does.clone()));
        let before = chosen();
        assert_eq!(s.ui(|ui| ui.current().unwrap().kind), kind, "{text}");
        if text == "compare" { assert_eq!(s.ui(|ui| ui.current().unwrap().key.clone()), picked); }
        match action {
            "admin" => s.admin(),
            "copy" => s.ctrl('c'),
            "show" => s.ctrl(Key::Return),
            _ => s.key(Key::Return),
        }
        assert!(s.is_open() && s.ui(|ui| !ui.win.get_trouble().is_empty()), "{text} {action}");
        assert_eq!(chosen(), before, "{text} {action}");
        assert_eq!(s.ui(|ui| ui.typed()), text);
        s.typing("x");
        assert_eq!(s.ui(|ui| ui.typed()), format!("{text}x"));
        assert_eq!(s.ui(|ui| ui.win.get_chosen()), 0);
        window::close();
    }
}

fn app_buttons_follow_the_selected_start_entry() {
    use desk_search::apps::App;
    let world = World::new();
    world.doer.apps.lock().unwrap().push(App {
        name: "Packaged Notes".into(), id: "Notes_123!App".into(), exe: String::new(),
    });
    let search = world.search();
    let open = || off::open(&search, off::screen([1240, 640], 1.0));
    let s = open();
    s.typing("packaged notes");
    assert!(s.ui(|ui| ui.win.get_app_detail() && !ui.win.get_can_admin() && !ui.win.get_can_locate()));
    for _ in 0..5 { s.key(Key::Tab); }
    assert_eq!(s.ui(|ui| ui.win.get_key_target()), 0);
    window::close();

    let s = open();
    s.typing("firefox");
    assert!(s.ui(|ui| ui.win.get_can_admin() && ui.win.get_can_locate()));
    for _ in 0..5 { s.key(Key::Tab); }
    *world.doer.refuse.lock().unwrap() = Some(String::new());
    s.key(Key::Return);
    assert!(s.is_open() && s.ui(|ui| ui.win.get_trouble().is_empty()));
    assert_eq!(s.ui(|ui| ui.win.get_key_target()), 5);
    assert!(world.doer.last().is_none());
    assert!(!world.home.join(r"data\search-opened.bin").exists());
    *world.doer.refuse.lock().unwrap() = None;
    s.key(Key::Return);
    assert_eq!(world.doer.last(), Some(Deed::Admin(r"shell:AppsFolder\Made.Firefox".into())));
    window::close();

    let s = open();
    s.typing("firefox");
    s.key(Key::Backtab);
    assert_eq!(s.ui(|ui| ui.win.get_key_target()), 6);
    s.key(Key::Return);
    assert_eq!(world.doer.last(), Some(Deed::ShowInFolder(r"C:\Made\Firefox.exe".into())));
    window::close();
}

fn refresh_keeps_actions_on_their_original_row() {
    use desk_search::apps::App;
    use desk_search::find::Does;
    use slint::ComponentHandle;
    let world = World::new();
    let search = world.search();
    let open = || off::open(&search, off::screen([1240, 640], 1.0));
    let replace = |name: &str, remove: &str| {
        let mut apps = world.doer.apps.lock().unwrap();
        apps.retain(|a| a.name != remove);
        apps.push(App { name: name.into(), id: made::id(name), exe: format!(r"C:\Made\{name}.exe") });
        drop(apps);
        search.core().refresh_now();
    };

    let s = open();
    s.typing("fire");
    for _ in 0..5 { s.key(Key::Tab); }
    replace("Fire", "");
    s.ui(|ui| ui.look_again());
    assert_eq!(s.ui(|ui| ui.current().unwrap().name.clone()), "Firefox");
    assert_eq!(s.ui(|ui| ui.win.get_key_target()), 5);
    replace("Loc", "Firefox");
    s.ui(|ui| ui.look_again());
    assert_eq!(s.ui(|ui| ui.win.get_key_target()), 0);
    window::close();

    let s = open();
    s.typing("loc");
    assert_eq!(s.ui(|ui| ui.current().unwrap().name.clone()), "Loc");
    replace("Other", "Loc");
    s.ui(|ui| ui.look_again());
    assert!(!s.ui(|ui| matches!(ui.current().unwrap().does, Does::Power(_))));
    let win = s.ui(|ui| ui.win.clone_strong());
    win.invoke_pick(0);
    assert!(s.ui(|ui| matches!(ui.current().unwrap().does, Does::Power(_))));
    win.invoke_do("run".into());
    assert!(s.is_open() && win.get_trouble().is_empty() && !win.get_power_open());
    window::close();
}

fn clear_needs_an_answer() {
    let world = World::new();
    let search = world.search();
    let file = world.config().folder.join(desk_search::used::FILE);
    let open = || off::open(&search, off::screen([1240, 640], 1.0));
    let s = open();
    s.typing("spotify");
    s.key(Key::Return);
    assert!(!s.is_open());
    let saved = fs::read(&file).unwrap();
    window::close();

    let s = open();
    s.typing("clear search history");
    let asking = || s.ui(|ui| ui.win.get_asking_clear());
    s.hold_enter();
    assert!(asking());
    assert_eq!(fs::read(&file).unwrap(), saved);
    s.key(Key::Return);
    assert!(!asking());
    for key in [Key::Tab, Key::LeftArrow, Key::RightArrow, Key::UpArrow, Key::DownArrow] {
        s.key(Key::Return);
        s.key(key);
        assert!(asking());
        s.key(Key::Escape);
        assert!(!asking());
    }
    s.key(Key::Return);
    assert!(asking());
    s.typing("x");
    assert!(!asking());
    window::close();
    let s = open();
    s.typing("clear search history");
    s.key(Key::Return);
    s.key(Key::Tab);
    assert_eq!(fs::read(&file).unwrap(), saved);
    s.key(Key::Return);
    assert!(!file.exists());
    window::close();
}

fn power_needs_a_second_press() {
    let world = World::new();
    let search = world.search();
    for (typed, name) in [("shut", "Shut down"), ("reboot", "Restart"), ("sle", "Sleep")] {
        let s = off::open(&search, off::screen([1240, 640], 1.0));
        s.typing(typed);
        s.hold_enter();
        s.key(Key::Return);
        // A second click on the row can't stand in for the confirmation button.
        s.ui(|ui| ui.act(desk_search::core::How::Enter));
        assert_eq!(s.ui(|ui| ui.win.get_confirm_power()).as_str(), name);
        assert!(s.ui(|ui| ui.win.get_trouble().is_empty()));
        s.key(Key::Escape);
        assert!(!s.ui(|ui| ui.win.get_power_open()));
        s.key(Key::Return);
        assert_eq!(s.ui(|ui| ui.win.get_confirm_power()).as_str(), name);
        std::thread::sleep(desk_search::stage::SECOND_PRESS);
        s.key(Key::Return);
        assert!(s.ui(|ui| ui.win.get_trouble().contains("Power actions aren’t available")));
        s.key(Key::Return);
        s.typing("x");
        assert!(!s.ui(|ui| ui.win.get_power_open()));
        assert!(s.ui(|ui| ui.win.get_confirm_power().is_empty()));
        window::close();
    }

    // The menu buttons share the guard. Sleep in the menu is still one choice.
    use slint::ComponentHandle;
    let s = off::open(&search, off::screen([1240, 640], 1.0));
    let win = s.ui(|ui| ui.win.clone_strong());
    win.invoke_power();
    win.invoke_power_action(3);
    win.invoke_power_action(3);
    assert_eq!(win.get_confirm_power().as_str(), "Shut down");
    assert!(win.get_trouble().is_empty());
    s.key(Key::Escape);
    win.invoke_power();
    win.invoke_power_action(1);
    assert!(win.get_trouble().contains("Power actions aren’t available"));
    window::close();
}

/// Enter twice on a file that's just gone. The second press was for that file, so it mustn't open what moved up.
fn a_second_enter_leaves_what_moved_up_alone() {
    use desk_search::window::{Page, Ui};
    use std::time::{Duration, Instant};
    let pause = desk_search::stage::SECOND_PRESS;
    let world = World::new();
    let search = world.search();
    let core = search.core().clone();
    let last = |name: &str| matches!(world.doer.last(), Some(Deed::File(p)) if p.ends_with(name));
    let none = || world.doer.did.lock().unwrap().is_empty();
    let fresh = |names: &[&str]| {
        core.forget().unwrap(); // what he opened last would come first
        for name in ["quokka box.txt", "quokka ledger.txt"] {
            let file = world.home.join("Household").join(name);
            if names.contains(&name) { fs::write(&file, "x").unwrap(); } else { let _ = fs::remove_file(&file); }
            core.watch.look_at(file);
        }
        core.watch.settled();
        world.doer.did.lock().unwrap().clear();
    };
    for others in [true, false] {
        for then in ["wait", "move", "type"] {
            fresh(if others { &["quokka box.txt", "quokka ledger.txt"] } else { &["quokka box.txt"] });
            let s = off::open(&search, off::screen([1240, 640], 1.0));
            s.typing("quokka");
            let name = || s.ui(|ui| ui.current().unwrap().name.clone());
            assert_eq!(name(), "quokka box.txt");
            fs::remove_file(world.home.join(r"Household\quokka box.txt")).unwrap();
            s.key(Key::Return);
            // The window hears of it when the list has changed.
            core.watch.settled();
            s.ui(|ui| ui.look_again());
            assert_ne!(name(), "quokka box.txt");
            assert!(s.ui(|ui| ui.win.get_trouble().contains("isn't there any more")));
            s.key(Key::Return);
            s.key(Key::Return);
            assert!(none() && s.is_open(), "a double press did {:?}", world.doer.last());
            // One he means works the first time.
            match then {
                "wait" => { s.draw(); std::thread::sleep(pause); }
                "move" => { s.key(Key::DownArrow); s.key(Key::UpArrow); }
                _ => s.typing(" "),
            }
            s.key(Key::Return);
            assert!(!s.is_open(), "{then}: the press he meant did nothing");
            if others { assert!(last("quokka ledger.txt")); } else { assert!(matches!(world.doer.last(), Some(Deed::Web(_)))); }
            window::close();
        }
    }

    // The Search page in the main window. Its actions run after the reply, on their own thread.
    for then in ["wait", "move", "type"] {
        fresh(&["quokka box.txt", "quokka ledger.txt"]);
        let mut page = Ui::<Page>::embedded(core.clone(), desk_search::stage::Shape::new(off::screen([1240, 640], 1.0), 66.0, 36.0), || {});
        let enter = |page: &mut Ui<Page>| { page.input("key", "run", 0); page.after_reply(|| {}); };
        page.input("edit", "quokka", 0);
        assert_eq!(page.current().unwrap().name, "quokka box.txt");
        fs::remove_file(world.home.join(r"Household\quokka box.txt")).unwrap();
        enter(&mut page);
        let began = Instant::now();
        while page.current().unwrap().name == "quokka box.txt" {
            assert!(began.elapsed() < Duration::from_secs(5), "the page keeps a file it says is off the list");
            std::thread::sleep(Duration::from_millis(10));
            page.input("refresh", "", 0);
        }
        enter(&mut page);
        std::thread::sleep(Duration::from_millis(200));
        assert!(none(), "a double press on the page did {:?}", world.doer.last());
        page.input("refresh", "", 0);
        match then {
            "wait" => { page.targets(); std::thread::sleep(pause); }
            "move" => { page.input("down", "", 0); page.input("up", "", 0); }
            _ => page.input("edit", "quokka ", 0),
        }
        enter(&mut page);
        let began = Instant::now();
        while none() && began.elapsed() < Duration::from_secs(3) { std::thread::sleep(Duration::from_millis(10)); }
        assert!(last("quokka ledger.txt"), "{then}: the press he meant on the page did nothing");
    }
    core.watch.end();
}

/// A better match turns up by itself. A key pressed before he can have seen it is for the row he saw. When that one has
/// gone, the key does nothing, and says so.
fn a_key_is_only_for_a_row_he_has_seen() {
    use desk_search::window::{Page, Ui};
    use std::time::Duration;
    let world = World::new();
    let search = world.search();
    let core = search.core().clone();
    let did = || std::mem::take(&mut *world.doer.did.lock().unwrap());
    let a_look = Duration::from_millis(200);
    let only = |names: &[&str]| {
        for name in ["quokka box.txt", "quokka ledger.txt"] {
            let file = world.home.join("Household").join(name);
            if names.contains(&name) { fs::write(&file, "x").unwrap(); } else { let _ = fs::remove_file(&file); }
            core.watch.look_at(file);
        }
        core.watch.settled();
    };
    let start = || {
        core.forget().unwrap(); // what he opened last would come first
        only(&["quokka ledger.txt"]);
        did();
    };
    // What each key does with a text file. It can't be run as administrator, and that's said.
    let right = |key: &str, name: &str, did: &[Deed]| match (key, did) {
        ("run", [Deed::File(p)]) | ("show", [Deed::ShowInFolder(p)]) => p.ends_with(name),
        ("path", [Deed::Copy(p)]) => p.ends_with(name),
        ("admin", []) => true,
        _ => false,
    };
    for key in ["run", "admin", "show", "path"] {
        for gone in [false, true] {
            let after: &[&str] = if gone { &["quokka box.txt"] } else { &["quokka box.txt", "quokka ledger.txt"] };
            start();
            let s = off::open(&search, off::screen([1240, 640], 1.0));
            s.typing("quokka");
            let name = || s.ui(|ui| ui.current().unwrap().name.clone());
            assert_eq!(name(), "quokka ledger.txt");
            s.draw();
            only(after);
            s.ui(|ui| ui.look_again());
            assert_eq!(name(), "quokka box.txt");
            match key {
                "run" => s.key(Key::Return),
                "admin" => s.admin(),
                "show" => s.ctrl(Key::Return),
                _ => s.ctrl('c'),
            }
            let done = did();
            if gone {
                assert_eq!(done, [], "{key} took a row he hadn't seen");
                assert!(s.is_open() && s.ui(|ui| ui.win.get_trouble().contains("The list changed")), "{key}");
                // Drawn, and he's had a moment to see it.
                s.draw();
                std::thread::sleep(a_look);
                s.key(Key::Return);
                assert!(right("run", "quokka box.txt", &did()) && !s.is_open());
            } else {
                assert!(right(key, "quokka ledger.txt", &done), "{key} did {done:?}");
                assert!(s.is_open() == (key == "admin"));
                assert_eq!(name(), "quokka ledger.txt", "{key}: another row is shown as chosen");
                if key == "admin" { assert!(s.ui(|ui| ui.win.get_trouble().contains("Choose an app"))); }
            }
            window::close();

            start();
            let mut page = Ui::<Page>::embedded(core.clone(), desk_search::stage::Shape::new(off::screen([1240, 640], 1.0), 66.0, 36.0), || {});
            page.input("edit", "quokka", 0);
            let mut seen = page.targets();
            // Two changes before the page has drawn either. Neither is what he saw.
            only(after);
            page.input("refresh", "", 0);
            page.input("refresh", "", 0);
            assert_eq!(page.current().unwrap().name, "quokka box.txt");
            page.page_input(&mut seen, "key", key, 0);
            page.after_reply(|| {});
            std::thread::sleep(a_look);
            let done = did();
            if !gone {
                assert!(right(key, "quokka ledger.txt", &done), "{key} on the page did {done:?}");
                assert_eq!(page.current().unwrap().name, "quokka ledger.txt", "{key}: the page shows another row as chosen");
                assert_eq!(*page.win.chosen.borrow(), 1, "{key}");
                continue;
            }
            assert_eq!(done, [], "{key} on the page took a row he hadn't seen");
            assert!(page.win.trouble.borrow().contains("The list changed"), "{key} on the page");
            // Drawn, and he's had a moment to see it.
            let mut seen = page.targets();
            page.page_input(&mut seen, "key", "run", 0);
            page.after_reply(|| {});
            for _ in 0..300 {
                if !world.doer.did.lock().unwrap().is_empty() { break; }
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(right("run", "quokka box.txt", &did()), "{key}: the press he meant on the page did nothing");
        }
    }
    // The window is stuck and draws nothing for a second. Then for longer than any window should be.
    for (gone, stuck, acts) in [(false, 1000, "quokka ledger.txt"), (true, 1000, ""), (true, 3100, "quokka box.txt")] {
        let after: &[&str] = if gone { &["quokka box.txt"] } else { &["quokka box.txt", "quokka ledger.txt"] };
        start();
        let s = off::open(&search, off::screen([1240, 640], 1.0));
        s.typing("quokka");
        s.draw();
        only(after);
        s.ui(|ui| ui.look_again());
        std::thread::sleep(Duration::from_millis(stuck));
        s.key(Key::Return);
        let done = did();
        if acts.is_empty() { assert_eq!(done, [], "it took a row that was never drawn"); }
        else { assert!(right("run", acts, &done), "stuck for {stuck} ms: {done:?}"); }
        window::close();

        start();
        let mut page = Ui::<Page>::embedded(core.clone(), desk_search::stage::Shape::new(off::screen([1240, 640], 1.0), 66.0, 36.0), || {});
        page.input("edit", "quokka", 0);
        let mut seen = page.targets();
        only(after);
        page.input("refresh", "", 0);
        std::thread::sleep(Duration::from_millis(stuck));
        page.page_input(&mut seen, "key", "run", 0);
        page.after_reply(|| {});
        std::thread::sleep(a_look);
        let done = did();
        if acts.is_empty() { assert_eq!(done, [], "the page took a row that was never drawn"); }
        else { assert!(right("run", acts, &done), "the page, stuck for {stuck} ms: {done:?}"); }
    }
    // Straight after typing or an arrow, it's for what's there now.
    for arrow in [false, true] {
        let s = off::open(&search, off::screen([1240, 640], 1.0));
        s.typing("fire");
        assert_eq!(s.ui(|ui| ui.current().unwrap().name.clone()), "Firefox");
        if arrow { s.draw(); s.key(Key::DownArrow); s.key(Key::UpArrow); }
        world.doer.apps.lock().unwrap().push(desk_search::apps::App { name: "Fire".into(), id: made::id("Fire"), exe: r"C:\Made\Fire.exe".into() });
        core.refresh_now();
        s.ui(|ui| ui.look_again());
        assert_eq!(s.ui(|ui| ui.current().unwrap().name.clone()), "Fire");
        s.key(Key::Return);
        assert_eq!(did(), [Deed::App(made::id("Fire"))]);
        assert!(!s.is_open());
        window::close();
        world.doer.apps.lock().unwrap().pop();
        core.refresh_now();
    }
    core.watch.end();
}

/// The row he saw is the same one only by its own ID and if Enter still does the same with it.
fn a_row_with_the_same_name_is_not_the_row_he_saw() {
    use desk_search::apps::App;
    let world = World::new();
    let search = world.search();
    let core = search.core().clone();
    let did = || std::mem::take(&mut *world.doer.did.lock().unwrap());
    let real = world.doer.apps.lock().unwrap().clone();
    let quill = |id: &str| App { name: "Quill".into(), id: id.into(), exe: format!(r"C:\Made\{id}.exe") };
    let apps = |ids: &[&str]| {
        *world.doer.apps.lock().unwrap() = ids.iter().map(|id| quill(id)).chain(real.iter().cloned()).collect();
        core.refresh_now();
    };
    let windows = |ids: &[isize]| {
        *world.doer.titles.lock().unwrap() = ids.iter().map(|&id| (id, "Marmot notes".into())).collect();
        core.refresh_now();
    };
    let see = |typed: &str| {
        core.forget().unwrap();
        did();
        let s = off::open(&search, off::screen([1240, 640], 1.0));
        s.typing(typed);
        s.draw();
        s
    };
    let does = |s: &off::Shown| s.ui(|ui| ui.current().unwrap().does.clone());
    let refused = |s: &off::Shown, why: &str| {
        s.key(Key::Return);
        assert_eq!(did(), [], "{why}");
        assert!(s.is_open() && s.ui(|ui| ui.win.get_trouble().contains("The list changed")), "{why}");
        window::close();
    };

    // Two apps with one name.
    for gone in [false, true] {
        apps(&["one"]);
        let s = see("quill");
        let saw = does(&s);
        apps(if gone { &["two"] } else { &["two", "one"] });
        s.ui(|ui| ui.look_again());
        assert_ne!(does(&s), saw, "the other one isn't on top, so this shows nothing");
        if gone { refused(&s, "another app with its name was started"); continue; }
        s.key(Key::Return);
        assert_eq!(did(), [Deed::App("one".into())]);
        assert!(!s.is_open());
        assert_eq!(does(&s), saw, "another row is shown as chosen");
        window::close();
    }
    // The same app, and Enter would switch to its window now instead of opening it.
    apps(&["one"]);
    let s = see("quill");
    // Both open, because an open one comes before one that isn't.
    world.doer.open.lock().unwrap().extend([("one".into(), 900), ("two".into(), 901)]);
    apps(&["two", "one"]);
    s.ui(|ui| ui.look_again());
    assert!(matches!(does(&s), desk_search::find::Does::Switch(901, _)));
    let now = core.find("quill").rows;
    assert!(now.iter().any(|r| matches!(&r.does, desk_search::find::Does::Switch(900, id) if id == "one")));
    refused(&s, "Enter did something else with the row he saw");
    world.doer.open.lock().unwrap().retain(|id, _| id != "one" && id != "two");
    apps(&[]);

    // Two windows with one title.
    for gone in [false, true] {
        windows(&[701]);
        let s = see("marmot");
        assert_eq!(does(&s), desk_search::find::Does::Deed(Deed::SwitchTo(701)));
        windows(if gone { &[702] } else { &[702, 701] });
        s.ui(|ui| ui.look_again());
        assert_eq!(does(&s), desk_search::find::Does::Deed(Deed::SwitchTo(702)));
        if gone { refused(&s, "another window with its title was brought up"); continue; }
        s.key(Key::Return);
        assert_eq!(did(), [Deed::SwitchTo(701)]);
        window::close();
    }
    windows(&[]);

    // Two files with one name.
    let (a, b) = (world.put(r"Household\marmot list.txt", "x"), world.home.join(r"Archives\marmot list.txt"));
    core.watch.look_at(a.clone());
    core.watch.settled();
    let s = see("marmot list");
    fs::rename(&a, &b).unwrap();
    core.watch.look_at(a.clone());
    core.watch.look_at(b.clone());
    core.watch.settled();
    s.ui(|ui| ui.look_again());
    assert_eq!(does(&s), desk_search::find::Does::Deed(Deed::File(b)));
    refused(&s, "a file with its name in another folder was opened");

    // He has typed or moved since, so the row he saw before doesn't count.
    for moved in [false, true] {
        apps(&["one"]);
        let s = see("quill");
        apps(&["two", "one"]);
        s.ui(|ui| ui.look_again());
        if moved { s.key(Key::DownArrow); s.key(Key::UpArrow); } else { s.key(Key::Backspace); s.typing("l"); }
        s.key(Key::Return);
        assert_eq!(did(), [Deed::App("two".into())], "moved: {moved}");
        window::close();
    }
    core.watch.end();
}

static BELL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn ring() { BELL.store(true, std::sync::atomic::Ordering::SeqCst); }

/// Wait for the page to be asked to look again, as the main window would.
fn rung(within: std::time::Duration) -> bool {
    let began = std::time::Instant::now();
    while began.elapsed() < within {
        if BELL.swap(false, std::sync::atomic::Ordering::SeqCst) { return true; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    false
}

fn a_refused_folder_does_not_replace_the_empty_answer() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
    let world = World::new();
    let dir = world.home.join("Workshop").join("locked");
    fs::create_dir(&dir).unwrap();
    let _held = fs::File::options().read(true).share_mode(0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(&dir).unwrap();
    let search = world.search();
    assert_eq!(search.core().watch.shared.denied(), 1);
    let s = off::open(&search, off::screen([1240, 640], 1.0));
    s.ui(|ui| ui.type_in("zzzzquokka"));
    assert_eq!(s.ui(|ui| ui.win.get_note().to_string()), format!(
        "No app, setting, or file has that name. It looks in {}, and it doesn't look inside files.", search.core().looked_in()
    ));
    window::close();
    search.stop();
}

fn pending_results_follow_the_selected_row() {
    use std::sync::atomic::Ordering::SeqCst;
    use std::time::{Duration, Instant};
    use desk_search::window::SLOW;
    let world = World::new();
    let search = world.search();
    // A series of short visits must not count as one long lookup.
    let s = off::open(&search, off::screen([1240, 640], 1.0));
    world.doer.hold_recent.store(true, SeqCst);
    s.ui(|ui| ui.work_apart());
    for app in ["spotify", "discord", "spotify", "discord"] {
        s.ui(|ui| ui.type_in(app));
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(135) {
            assert_eq!(s.ui(|ui| ui.win.get_shown_status().to_string()), "");
            off::pump();
        }
    }
    world.doer.hold_recent.store(false, SeqCst);
    window::close();
    for (hold, fail) in [(false, false), (true, false), (true, true)] {
        let s = off::open(&search, off::screen([1240, 640], 1.0));
        let words = || s.ui(|ui| ui.win.get_shown_status().to_string());
        world.doer.hold_recent.store(hold, SeqCst);
        let start = Instant::now();
        s.ui(|ui| {
            ui.work_apart();
            ui.type_in("spotify");
            assert!(!ui.win.get_detail_wait().is_empty());
        });
        let size = s.size();
        while start.elapsed() < SLOW + Duration::from_millis(120) {
            off::pump();
            if !hold || start.elapsed() < Duration::from_millis(280) { assert_eq!(words(), ""); }
        }
        if hold {
            assert_eq!(words(), "Still looking for recent files.");
            assert_eq!(s.size(), size);
            if fail { *world.doer.refuse.lock().unwrap() = Some("recent".into()); }
            world.doer.hold_recent.store(false, SeqCst);
            while !s.ui(|ui| ui.win.get_detail_wait().is_empty()) {
                assert!(start.elapsed() < Duration::from_secs(3));
                off::pump();
            }
            assert_eq!(words(), "");
            assert_eq!(s.size(), size);
        }
        s.ui(|ui| ui.type_in("zzzzquokka"));
        assert_eq!(words(), "");
        window::close();
    }
    search.stop();
}

/// One Enter on something slow says so by itself, once, and in grey. Something quick never shows a word.
fn a_slow_action_says_so_after_one_press() {
    use slint::ComponentHandle;
    use desk_search::window::{Page, SLOW, Ui};
    use std::sync::atomic::Ordering::SeqCst;
    use std::time::{Duration, Instant};
    let world = World::new();
    let search = world.search();
    let core = search.core().clone();
    let did = || world.doer.did.lock().unwrap().len();
    let said = |s: &off::Shown| s.is_open() && s.ui(|ui| !ui.win.get_trouble().is_empty());
    for (typed, words, again) in [
        ("spotify", "Still opening Spotify.", "Still working on Spotify. Try again in a moment."),
        ("discord", "Still switching to Discord.", "Still working on Discord. Try again in a moment."),
        ("boiler manual", "Still opening boiler manual.pdf.", "Still working on the previous action. Try again in a moment."),
    ] {
        // Nothing flashes up for one that takes a moment.
        for takes in [0, 150] {
            let s = off::open(&search, off::screen([1240, 640], 1.0));
            s.ui(|ui| ui.work_apart());
            s.typing(typed);
            let before = did();
            world.doer.hold.store(takes > 0, SeqCst);
            let began = Instant::now();
            s.key(Key::Return);
            while s.is_open() {
                assert!(!said(&s), "{typed}: words for something that took {takes} ms");
                assert!(began.elapsed() < Duration::from_secs(3), "{typed} never finished");
                if began.elapsed() >= Duration::from_millis(takes) { world.doer.hold.store(false, SeqCst); }
                off::pump();
            }
            assert_eq!(did(), before + 1);
            // The wait it left behind must not reach the next window.
            let s = off::open(&search, off::screen([1240, 640], 1.0));
            while began.elapsed() < SLOW + Duration::from_millis(100) { off::pump(); }
            assert!(!said(&s));
            window::close();
        }

        let s = off::open(&search, off::screen([1240, 640], 1.0));
        s.ui(|ui| ui.work_apart());
        s.typing(typed);
        let before = did();
        world.doer.hold.store(true, SeqCst);
        let began = Instant::now();
        s.key(Key::Return);
        while !said(&s) {
            assert!(began.elapsed() < Duration::from_secs(2), "{typed}: one press, and nothing said it was working");
            off::pump();
        }
        assert!(began.elapsed() >= SLOW);
        assert_eq!(s.ui(|ui| (ui.win.get_trouble().to_string(), ui.win.get_working())), (words.into(), true));
        // A second press is refused, and that's in red.
        s.key(Key::Return);
        assert_eq!(s.ui(|ui| (ui.win.get_trouble().to_string(), ui.win.get_working())), (again.into(), false));
        world.doer.hold.store(false, SeqCst);
        while s.is_open() { off::pump(); assert!(began.elapsed() < Duration::from_secs(5)); }
        assert_eq!(did(), before + 1, "{typed} was opened more than once");
    }

    // Once he has typed or moved, they don't come by themselves, and they go if they're there.
    for (then, shown) in [("type", false), ("type", true), ("down", false), ("down", true), ("tab", false), ("tab", true), ("power", true)] {
        let s = off::open(&search, off::screen([1240, 640], 1.0));
        s.ui(|ui| ui.work_apart());
        s.typing("spotify");
        let before = did();
        world.doer.hold.store(true, SeqCst);
        let began = Instant::now();
        s.key(Key::Return);
        while if shown { !said(&s) } else { began.elapsed() < Duration::from_millis(60) } {
            assert!(began.elapsed() < Duration::from_secs(2));
            off::pump();
        }
        assert_eq!(said(&s), shown);
        match then {
            "type" => s.typing("x"),
            "down" => s.key(Key::DownArrow),
            "tab" => s.key(Key::Tab),
            _ => { let win = s.ui(|ui| ui.win.clone_strong()); win.invoke_power(); }
        }
        let moved = Instant::now();
        while moved.elapsed() < SLOW + Duration::from_millis(100) {
            assert!(!said(&s), "{then}, shown {shown}: the words were still there");
            off::pump();
        }
        if matches!(then, "type" | "down") {
            s.key(Key::Return);
            assert!(s.ui(|ui| ui.win.get_trouble().starts_with("Still working on") && !ui.win.get_working()), "{then}, shown {shown}");
        }
        world.doer.hold.store(false, SeqCst);
        while s.is_open() { off::pump(); assert!(began.elapsed() < Duration::from_secs(5)); }
        assert_eq!(did(), before + 1);

        let action = match then { "type" => ("edit", "spotifyx"), "down" => ("down", ""), "tab" => ("key", "tab"), _ => ("power", "") };
        let mut page = Ui::<Page>::embedded(core.clone(), desk_search::stage::Shape::new(off::screen([1240, 640], 1.0), 66.0, 36.0), || {});
        page.input("edit", "spotify", 0);
        BELL.store(false, SeqCst);
        world.doer.hold.store(true, SeqCst);
        page.input("key", "run", 0);
        page.after_reply(ring);
        if shown {
            assert!(rung(Duration::from_secs(2)));
            page.input("refresh", "", 0);
        } else {
            std::thread::sleep(Duration::from_millis(60));
        }
        assert_eq!(page.win.trouble.borrow().starts_with("Still "), shown);
        page.input(action.0, action.1, 0);
        assert_eq!(*page.win.trouble.borrow(), "", "the page, {then}, shown {shown}");
        // It's still told to look again when the action is slow.
        if !shown { assert!(rung(Duration::from_secs(2))); }
        page.input("refresh", "", 0);
        assert_eq!(*page.win.trouble.borrow(), "", "the page, {then}, shown {shown}: they came later");
        if matches!(then, "type" | "down") {
            page.input("key", "run", 0);
            assert!(page.win.trouble.borrow().starts_with("Still working on") && !*page.win.working.borrow(), "the page, {then}, shown {shown}");
        }
        world.doer.hold.store(false, SeqCst);
        assert!(rung(Duration::from_secs(3)));
        page.input("refresh", "", 0);
        assert_eq!((page.win.trouble.borrow().as_str(), did()), ("", before + 2));
    }

    // When it was slow and then failed, that's in red.
    let s = off::open(&search, off::screen([1240, 640], 1.0));
    s.ui(|ui| ui.work_apart());
    s.typing("spotify");
    world.doer.hold.store(true, SeqCst);
    let began = Instant::now();
    s.key(Key::Return);
    while !said(&s) { off::pump(); assert!(began.elapsed() < Duration::from_secs(2)); }
    *world.doer.refuse.lock().unwrap() = Some("it can't be found".into());
    world.doer.hold.store(false, SeqCst);
    while s.ui(|ui| ui.win.get_working()) { off::pump(); assert!(began.elapsed() < Duration::from_secs(5)); }
    assert!(s.is_open() && s.ui(|ui| ui.win.get_trouble().contains("didn't open")));
    *world.doer.refuse.lock().unwrap() = None;
    window::close();

    // The Search page, which only hears that it should look again.
    for takes in [0, 150, 900] {
        let mut page = Ui::<Page>::embedded(core.clone(), desk_search::stage::Shape::new(off::screen([1240, 640], 1.0), 66.0, 36.0), || {});
        page.input("edit", "spotify", 0);
        let before = did();
        BELL.store(false, SeqCst);
        world.doer.hold.store(takes > 0, SeqCst);
        let began = Instant::now();
        page.input("key", "run", 0);
        page.after_reply(ring);
        let mut heard = Vec::new();
        while began.elapsed() < Duration::from_millis(takes + 500) {
            if began.elapsed() >= Duration::from_millis(takes) { world.doer.hold.store(false, SeqCst); }
            if rung(Duration::from_millis(10)) {
                page.input("refresh", "", 0);
                heard.push((began.elapsed(), page.win.trouble.borrow().to_string()));
            }
        }
        assert_eq!(did(), before + 1);
        assert_eq!(heard.last().unwrap().1, "", "the words stay after it's done");
        let words: Vec<_> = heard.iter().filter(|h| !h.1.is_empty()).collect();
        if takes < 300 { assert!(words.is_empty(), "{takes} ms: {words:?}"); }
        else { assert!(words.len() == 1 && words[0].1 == "Still opening Spotify." && words[0].0 < Duration::from_millis(700), "{heard:?}"); }
    }
    core.watch.end();
}

/// An app can open or close after its row was drawn, and then Enter does the other thing. The words are for what was done.
fn the_slow_words_say_what_is_really_being_done() {
    use desk_search::window::{Page, Ui};
    use std::sync::atomic::Ordering::SeqCst;
    use std::time::{Duration, Instant};
    let world = World::new();
    let search = world.search();
    let core = search.core().clone();
    let screen = || off::screen([1240, 640], 1.0);
    // Whether it's open when the row is drawn, and when he presses Enter.
    for (drawn, pressed) in [(true, true), (true, false), (false, true), (false, false)] {
        for in_page in [false, true] {
            let what = format!("open when drawn {drawn}, when pressed {pressed}, in the page {in_page}");
            let opens = |yes: bool| {
                let mut open = world.doer.open.lock().unwrap();
                if yes { open.insert("Made.Spotify".into(), 77); } else { open.remove("Made.Spotify"); }
            };
            opens(drawn);
            core.look_at_windows();
            let verb = |verb: String| assert_eq!(verb, if drawn { "Switch to" } else { "Open" }, "{what}");
            let words = if pressed { "Still switching to Spotify." } else { "Still opening Spotify." };
            let deed = if pressed { Deed::SwitchTo(77) } else { Deed::App("Made.Spotify".into()) };
            let began = Instant::now();
            if in_page {
                let mut page = Ui::<Page>::embedded(core.clone(), desk_search::stage::Shape::new(screen(), 66.0, 36.0), || {});
                page.input("edit", "spotify", 0);
                verb(page.current().unwrap().verb.clone());
                opens(pressed);
                BELL.store(false, SeqCst);
                world.doer.hold.store(true, SeqCst);
                page.input("key", "run", 0);
                page.after_reply(ring);
                while page.win.trouble.borrow().is_empty() {
                    assert!(began.elapsed() < Duration::from_secs(3), "{what}: nothing was said");
                    if rung(Duration::from_millis(10)) { page.input("refresh", "", 0); }
                }
                assert_eq!((page.win.trouble.borrow().as_str(), *page.win.working.borrow()), (words, true), "{what}");
                assert_eq!(world.doer.last(), Some(deed), "{what}");
                world.doer.hold.store(false, SeqCst);
                assert!(rung(Duration::from_secs(3)));
                page.input("refresh", "", 0);
                assert_eq!(page.win.trouble.borrow().as_str(), "", "{what}");
            } else {
                let s = off::open(&search, screen());
                s.ui(|ui| ui.work_apart());
                s.typing("spotify");
                verb(s.ui(|ui| ui.current().unwrap().verb.clone()));
                opens(pressed);
                world.doer.hold.store(true, SeqCst);
                s.key(Key::Return);
                while s.ui(|ui| ui.win.get_trouble().is_empty()) {
                    assert!(began.elapsed() < Duration::from_secs(3), "{what}: nothing was said");
                    off::pump();
                }
                assert_eq!(s.ui(|ui| (ui.win.get_trouble().to_string(), ui.win.get_working())), (words.into(), true), "{what}");
                assert_eq!(world.doer.last(), Some(deed), "{what}");
                world.doer.hold.store(false, SeqCst);
                while s.is_open() { off::pump(); assert!(began.elapsed() < Duration::from_secs(5)); }
            }
        }
    }
    core.watch.end();
}

/// The page looks again once, when the action ends, so a file it calls gone has to be off the list by then.
fn a_file_the_page_says_is_gone_is_off_its_list() {
    use desk_search::window::{Page, Ui};
    let world = World::new();
    let search = world.search();
    let core = search.core().clone();
    for n in 0..5 {
        let file = world.put(&format!(r"Household\quokka {n}.txt"), "x");
        core.watch.look_at(world.put(r"Household\quokka z.txt", "x"));
        core.watch.look_at(file.clone());
        core.watch.settled();
        let mut page = Ui::<Page>::embedded(core.clone(), desk_search::stage::Shape::new(off::screen([1240, 640], 1.0), 66.0, 36.0), || {});
        page.input("edit", "quokka", 0);
        assert_eq!(page.current().unwrap().name, format!("quokka {n}.txt"));
        fs::remove_file(&file).unwrap();
        BELL.store(false, std::sync::atomic::Ordering::SeqCst);
        page.input("key", "run", 0);
        page.after_reply(ring);
        assert!(rung(std::time::Duration::from_secs(3)));
        page.input("refresh", "", 0);
        assert!(page.win.trouble.borrow().contains("off the list"));
        assert_eq!(page.current().unwrap().name, "quokka z.txt", "it's still on the list");
    }
    core.watch.end();
}

#[test]
fn by_keyboard() {
    use slint::ComponentHandle;
    off::begin();
    let _com = desk_search::apps::Com::new();
    actions_keep_the_keyboard();
    clear_needs_an_answer();
    power_needs_a_second_press();
    refresh_keeps_actions_on_their_original_row();
    app_buttons_follow_the_selected_start_entry();
    a_second_enter_leaves_what_moved_up_alone();
    a_refused_folder_does_not_replace_the_empty_answer();
    pending_results_follow_the_selected_row();
    a_slow_action_says_so_after_one_press();
    the_slow_words_say_what_is_really_being_done();
    a_key_is_only_for_a_row_he_has_seen();
    a_file_the_page_says_is_gone_is_off_its_list();
    a_row_with_the_same_name_is_not_the_row_he_saw();
    let world = World::new().with_t3(&["harbor-map"]);
    let search = world.search();
    let open = || off::open(&search, off::screen([1240, 640], 1.0));
    let name = |s: &off::Shown| s.ui(|ui| ui.current().map(|c| c.name.clone()).unwrap_or_default());

    // The count below a full list needs its own line, even when the window hits its height limit.
    let s = open();
    s.typing("settings");
    s.draw();
    let shown = s.ui(|ui| {
        use slint::Model;
        assert!(ui.win.get_left() > 0);
        ui.win.get_rows().row_count()
    });
    let needed = (desk_search::stage::HEADER + shown as f32 * desk_search::stage::LINE + 4.6 + 1.8) * s.shape.rem;
    assert!(needed <= s.size()[1] as f32 + 1.0, "{shown} rows need {needed} pixels, got {}", s.size()[1]);
    s.key(Key::PageDown);
    assert_eq!(s.ui(|ui| ui.win.get_chosen()), shown as i32);
    window::close();

    // With room below the usual height, an error grows the window without moving the last visible result.
    let s = off::open(&search, off::screen([1920, 1080], 1.25));
    s.typing("settings");
    s.draw();
    let rows = || s.ui(|ui| {
        use slint::Model;
        (ui.win.get_from(), ui.win.get_rows().row_count())
    });
    let before = rows();
    for _ in 1..before.1 { s.key(Key::DownArrow); }
    let height = s.size()[1];
    s.ui(|ui| ui.say("That file isn't there any more.".into()));
    s.draw();
    assert!(s.size()[1] > height);
    assert_eq!(rows(), before);
    window::close();

    // Find, look, go down, and open.
    let s = open();
    s.draw();
    s.typing("compare");
    assert_eq!(s.ui(|ui| ui.typed()), "compare");
    let top = name(&s);
    s.key(Key::DownArrow);
    assert_ne!((name(&s), s.ui(|ui| ui.win.get_place().to_string())), (top.clone(), String::new()));
    s.key(Key::UpArrow);
    s.key(Key::UpArrow);
    assert_eq!(name(&s), top, "up from the top stays there");
    assert!(s.ui(|ui| ui.win.get_two()));
    s.key(Key::Return);
    assert!(!s.is_open());
    assert!(matches!(world.doer.last(), Some(Deed::File(_))));
    window::close();

    let s = open();
    s.typing("firefox");
    s.admin();
    assert_eq!(world.doer.last(), Some(Deed::Admin(r"shell:AppsFolder\Made.Firefox".into())));
    window::close();

    let s = open();
    s.typing("compare");
    assert!(name(&s).starts_with("compare"));
    s.key(Key::PageDown);
    assert_eq!(name(&s), "Search the web for \"compare\"");
    s.key(Key::Return);
    assert_eq!(world.doer.last(), Some(Deed::Web("compare".into())));
    window::close();

    // The other two keys.
    let s = open();
    s.typing("boiler");
    s.ctrl(Key::Return);
    assert!(matches!(world.doer.last(), Some(Deed::ShowInFolder(_))));
    window::close();
    let s = open();
    s.typing("boiler");
    s.ctrl('c');
    assert!(matches!(world.doer.last(), Some(Deed::Copy(_))));
    window::close();
    // On something with no path they do nothing.
    let s = open();
    s.typing("spotify");
    s.ctrl('c');
    s.ctrl(Key::Return);
    assert!(s.is_open());

    // Tab selects the footer while typing still goes to the box. Escape closes the search.
    s.key(Key::Tab);
    assert_eq!(s.ui(|ui| ui.win.get_key_target()), 1);
    s.typing("x");
    assert_eq!(s.ui(|ui| ui.typed()), "spotifyx");
    s.key(Key::Escape);
    let mut still = false;
    window::with(|_| still = true);
    assert!(!still);

    // Every footer action is reachable by keyboard, and restarting requires confirmation.
    let s = open();
    s.key(Key::Tab);
    s.key(Key::Return);
    assert!(s.ui(|ui| ui.win.get_all_apps()));
    s.key(Key::Escape);
    assert!(s.ui(|ui| ui.win.get_home()));
    s.key(Key::Tab);
    s.key(Key::Tab);
    s.key(Key::Return);
    s.key(Key::DownArrow);
    s.key(Key::DownArrow);
    s.key(Key::Return);
    assert_eq!(s.ui(|ui| ui.win.get_confirm_power()).as_str(), "Restart");
    assert!(s.ui(|ui| ui.win.get_trouble().is_empty()));
    s.key(Key::Return);
    assert_eq!(s.ui(|ui| ui.win.get_confirm_power()).as_str(), "Restart");
    std::thread::sleep(desk_search::stage::SECOND_PRESS);
    s.key(Key::Return);
    assert!(s.ui(|ui| ui.win.get_trouble().contains("Power actions aren’t available")));
    s.key(Key::Escape);

    // A long way down and back, a page at a time.
    let s = open();
    s.typing("e");
    s.key(Key::PageDown);
    s.key(Key::PageDown);
    let (from, chosen, count) = s.ui(|ui| (ui.win.get_from(), ui.win.get_chosen(), ui.win.get_count()));
    assert!(from > 0 && chosen >= from && chosen < count);
    // A click in a scrolled list leaves it still, so a double-click lands on one row.
    s.ui(|ui| ui.win.clone_strong()).invoke_pick(from + 1);
    assert_eq!(s.ui(|ui| (ui.win.get_from(), ui.win.get_chosen())), (from, from + 1));
    (0..40).for_each(|_| s.key(Key::PageDown));
    assert_eq!(s.ui(|ui| ui.win.get_chosen()), s.ui(|ui| ui.win.get_count()) - 1);
    (0..40).for_each(|_| s.key(Key::PageUp));
    assert_eq!(s.ui(|ui| ui.win.get_chosen()), 0);
    // Typing starts at the top again.
    s.key(Key::DownArrow);
    s.typing("v");
    assert_eq!(s.ui(|ui| ui.win.get_chosen()), 0);
    window::close();

    // Deleted before Enter: it says so and stays open, and the row goes.
    let s = open();
    s.typing("packing");
    fs::remove_file(world.home.join(r"Household\Travel\packing list.txt")).unwrap();
    s.key(Key::Return);
    assert!(s.is_open());
    assert!(s.ui(|ui| ui.win.get_trouble().contains("isn't there any more")));
    let tall = s.size()[1];
    s.draw();
    search.core().watch.settled();
    s.key(Key::Backspace);
    assert!(s.ui(|ui| ui.win.get_trouble().is_empty()), "typing clears it");
    s.typing("g");
    assert!(name(&s).starts_with("Search the web"));
    assert!(s.size()[1] < tall);
    // Two Enters in a row on something that fails say the same thing twice, and nothing breaks.
    s.ctrl('a');
    s.typing("lights off");
    s.key(Key::Return);
    s.key(Key::Return);
    assert!(s.ui(|ui| ui.win.get_trouble().contains("isn't plugged in")));
    window::close();

    // New files turn up while it's open, and what he's on stays where it is.
    let s = open();
    s.typing("compare");
    s.key(Key::DownArrow);
    let (was, place) = (name(&s), s.ui(|ui| ui.win.get_place()));
    world.put(r"Workshop\compare.html", "newest");
    search.core().watch.settled();
    s.ui(|ui| ui.look_again());
    assert_eq!((name(&s), s.ui(|ui| ui.win.get_place())), (was, place));
    window::close();
}
