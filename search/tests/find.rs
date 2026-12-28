//! The right thing on top, and what Enter does with it, with made-up files and a stand-in for Windows.

#[path = "../src/bin/try_search/made.rs"]
mod made;

use std::fs;

use desk_search::Search;
use desk_search::act::Deed;
use desk_search::core::How;
use desk_search::find::{Does, Found, Kind};
use made::{World, id};

fn first(s: &Search, typed: &str) -> Found {
    let r = s.core().find(typed);
    r.rows.into_iter().next().unwrap_or_else(|| s.core().web(typed))
}

fn world() -> World {
    World::new().with_t3(&["harbor-map", "paper-lantern"])
}

#[test]
fn the_right_thing_is_on_top() {
    let w = world();
    // Folders deep down with just that name, which half a million names always have.
    w.put(r"Workshop\recipe-box\parts\fire\one.txt", "");
    w.put(r"Workshop\recipe-box\parts\memory\one.txt", "");
    // Programs' own files are named after every word there is.
    w.put(r"Workshop\recipe-box\parts\game\assets\sounds\sets\stem\one.txt", "");
    let s = w.search();
    let wanted = [
        ("fire", "Firefox"),
        ("firefx", "Firefox"),
        ("fierfox", "Firefox"),
        ("disc", "Discord"),
        ("discrod", "Discord"),
        ("vsc", "Visual Studio Code"),
        ("vscode", "Visual Studio Code"),
        ("task man", "Task Manager"),
        ("ps", "Windows PowerShell"),
        ("calc", "Calculator"),
        ("notepd", "Notepad"),
        ("bluetooth", "Bluetooth"),
        ("uninstall", "Installed apps"),
        ("volume", "Sound"),
        ("wifi", "Wi-Fi"),
        ("dark mode", "Colours"),
        ("memory", "What's eating memory"),
        ("stem", "Steam"),
        ("microphone", "Microphone privacy"),
        ("keyboard", "Typing"),
        ("ram", "What's eating memory"),
        ("lights off", "Lights off"),
        ("evening", "Evening look"),
        ("gaming look", "Gaming look"),
        ("harbor", "harbor-map"),
        ("readme harbor", "README.md"),
        ("compare.png", "compare.png"),
        ("lisbon", "Lisbon itinerary.md"),
        ("quarterly", "quarterly report.pdf"),
        ("cover leter", "cover letter.docx"),
        ("boiler", "boiler manual.pdf"),
        ("12.5% of 840", "105"),
        ("180 lb in kg", "81.6466 kg"),
        ("72 f to c", "22.2222 °C"),
    ];
    let wrong: Vec<_> = wanted.iter().map(|(t, n)| (t, n, first(&s, t).name)).filter(|(_, n, got)| got != **n).collect();
    assert!(wrong.is_empty(), "typed, wanted, got: {wrong:#?}");
    assert_eq!(first(&s, "quasar").kind, Kind::Web);
    assert!(!s.core().find("2026").rows.iter().any(|r| r.name.contains("2027")));
}

#[test]
fn what_he_opens_moves_up_and_it_can_be_forgotten() {
    let w = world();
    let s = w.search();
    let find = |s: &Search, name: &str, near: &str| s.core().find("compare").rows.into_iter().find(|r| r.name == name && r.near.contains(near)).unwrap();
    assert_ne!(first(&s, "compare").near, "round2\\ui");
    for _ in 0..3 {
        s.core().act(&find(&s, "compare.html", "round2"), How::Enter).unwrap();
    }
    assert_eq!((first(&s, "compare").name.as_str(), first(&s, "compare").near.as_str()), ("compare.html", "round2\\ui"));
    assert_eq!(first(&s, "").name, "compare.html", "and it's there before he types");
    // It's still there after a restart, and it only holds names.
    drop(s);
    // The file is locked with his sign-in, so not even the name can be read out of it.
    let kept = fs::read(w.home.join(r"data\search-opened.bin")).unwrap();
    assert!(!kept.windows(7).any(|w| w == b"compare") && !kept.windows(5).any(|w| w == b"Round"));
    let s = w.search();
    assert_eq!(first(&s, "compare").near, "round2\\ui");
    let row = s.core().find("forget what").rows.remove(0);
    assert_eq!(row.does, Does::Forget);
    s.core().act(&row, How::Enter).unwrap();
    assert!(!w.home.join(r"data\search-opened.bin").exists());
    assert_ne!(first(&s, "compare").near, "round2\\ui");
}

#[test]
fn enter_does_what_the_row_says() {
    let w = world();
    let s = w.search();
    let go = |typed: &str, how| s.core().act(&first(&s, typed), how);
    let did = |typed: &str, how| {
        go(typed, how).unwrap();
        w.doer.last().unwrap()
    };
    let file = w.home.join(r"Household\Home\boiler manual.pdf");
    assert_eq!(did("boiler", How::Enter), Deed::File(file.clone()));
    assert_eq!(did("boiler", How::ShowInFolder), Deed::ShowInFolder(file.clone()));
    assert_eq!(did("boiler", How::CopyPath), Deed::Copy(file.to_string_lossy().into()));
    assert_eq!(did("spotify", How::Enter), Deed::App(id("Spotify")));
    assert!(matches!(did("firefox", How::Enter), Deed::SwitchTo(_)), "it's open");
    assert_eq!(did("bluetooth", How::Enter), Deed::Link("ms-settings:bluetooth".into()));
    assert_eq!(did("harbor", How::Enter), Deed::Link("t3code://threads/made-place/new-0".into()), "the newest chat that's neither gone nor another's child");
    assert_eq!(did("12*12", How::Enter), Deed::Copy("144".into()));
    assert_eq!(did("quasar glue", How::Enter), Deed::Web("quasar glue".into()));
    go("evening", How::Enter).unwrap();
    assert_eq!(*w.host.ran.lock().unwrap(), ["look:Evening"]);
}

#[test]
fn what_goes_wrong_is_said_and_logged() {
    let w = world();
    let s = w.search();
    let fails = |row: &Found, how, says: &str| {
        let e = s.core().act(row, how).unwrap_err();
        assert!(e.contains(says), "{e}");
        assert!(w.host.logged(&format!("search: FAILED {e}")), "in the log");
    };
    // Deleted between finding it and Enter.
    let row = first(&s, "boiler");
    fs::remove_file(row.path().unwrap()).unwrap();
    fails(&row, How::Enter, "boiler manual.pdf isn't there any more");
    s.core().watch.settled();
    assert_eq!(first(&s, "boiler").kind, Kind::Web);
    // Closed since: it's started instead.
    let row = first(&s, "firefox");
    w.doer.open.lock().unwrap().clear();
    s.core().act(&row, How::Enter).unwrap();
    assert_eq!(w.doer.last(), Some(Deed::App(id("Firefox"))));
    // Removed.
    let row = first(&s, "spotify");
    w.doer.apps.lock().unwrap().retain(|a| a.name != "Spotify");
    *w.doer.refuse.lock().unwrap() = Some("Windows can't find it".into());
    fails(&row, How::Enter, "Spotify isn't installed any more");
    assert_eq!(first(&s, "spotify").kind, Kind::Web);
    fails(&first(&s, "steam"), How::Enter, "Steam didn't open: Windows can't find it.");
    fails(&first(&s, "12*12"), How::Enter, "didn't work");
    fails(&first(&s, "quasar"), How::Enter, "didn't work");
    fails(&first(&s, "lights off"), How::Enter, "the keyboard isn't plugged in");
}

#[test]
fn a_t3_chat_with_a_zero_byte_in_its_id_is_left_out() {
    let s = world().search();
    assert_eq!(s.core().find("quarry-ledger").count, 0);
}

#[test]
fn t3_changing_its_database_only_loses_t3() {
    let w = world();
    fs::write(w.home.join(r"t3\statev2.sqlite"), "something else entirely, and long enough to be read as one").unwrap();
    let s = w.search();
    assert_eq!(first(&s, "harbor").kind, Kind::Folder);
    assert!(w.host.logged("FAILED to read T3's projects"));
    assert_eq!(w.host.log.lock().unwrap().iter().filter(|l| l.contains("T3's projects")).count(), 1, "said once");
}

#[test]
fn it_looks_everywhere_it_says() {
    let w = world();
    let s = w.search();
    assert_eq!(s.core().looked_in(), "Workshop, Household, Archives, Reading Room, Shared, Downloads, Videos, and Music");
    // By its folder too, and in any order.
    assert_eq!(first(&s, "invoice money").name, "invoice 0412.pdf");
    assert_eq!(first(&s, "money invoice").name, "invoice 0412.pdf");
    let r = s.core().find("e");
    assert!(r.count >= r.rows.len() && r.rows.len() <= 300);
}
