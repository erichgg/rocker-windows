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

#[test]
fn by_keyboard() {
    use slint::ComponentHandle;
    off::begin();
    let _com = desk_search::apps::Com::new();
    actions_keep_the_keyboard();
    power_needs_a_second_press();
    refresh_keeps_actions_on_their_original_row();
    app_buttons_follow_the_selected_start_entry();
    let world = World::new().with_t3(&["harbor-map"]);
    let search = world.search();
    let open = || off::open(&search, off::screen([1240, 640], 1.0));
    let name = |s: &off::Shown| s.ui(|ui| ui.current().map(|c| c.name.clone()).unwrap_or_default());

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
