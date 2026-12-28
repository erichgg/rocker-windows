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

#[test]
fn by_keyboard() {
    off::begin();
    let _com = desk_search::apps::Com::new();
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
    assert!(s.ui(|ui| ui.win.get_trouble().contains("Power actions aren’t available")));
    s.key(Key::Escape);

    // A long way down and back, a page at a time.
    let s = open();
    s.typing("e");
    s.key(Key::PageDown);
    s.key(Key::PageDown);
    let (from, chosen, count) = s.ui(|ui| (ui.win.get_from(), ui.win.get_chosen(), ui.win.get_count()));
    assert!(from > 0 && chosen >= from && chosen < count);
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
