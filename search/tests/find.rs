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
fn power_commands_beat_settings_but_an_exact_app_beats_a_prefix() {
    use desk_search::apps::App;
    use desk_search::start::Power::*;
    let w = world();
    w.doer.apps.lock().unwrap().push(App { name: "Rest".into(), id: "Made.Rest".into(), exe: r"C:\Made\Rest.exe".into() });
    let s = w.search();
    for (typed, action) in [
        ("shut down", ShutDown), ("shut", ShutDown), ("shutdown", ShutDown), ("power off", ShutDown),
        ("restart", Restart), ("ReBoot", Restart), ("sleep", Sleep), ("lock", Lock),
    ] {
        let row = first(&s, typed);
        assert_eq!(row.does, Does::Power(action), "{typed}");
        assert!(row.key.is_empty());
        assert!(s.core().act(&row, How::Enter).is_err());
    }
    let update = s.core().find("restart").rows.into_iter().skip(1).find(|r| r.name == "Windows Update").unwrap();
    assert_eq!(first(&s, "rest").kind, Kind::App);
    for text in ["slepe", "pow", "power", "power of"] {
        assert!(!s.core().find(text).rows.iter().any(|r| matches!(r.does, Does::Power(_))), "{text}");
    }
    assert!(w.doer.last().is_none());
    s.core().pick("restart", &update, How::Enter).unwrap();
    assert_eq!(first(&s, "restart").does, Does::Power(Restart));
}

#[test]
fn every_caption_switches_to_its_own_window_and_is_never_saved() {
    let w = world();
    *w.doer.titles.lock().unwrap() = vec![
        (501, "Juniper green - Notes".into()), (502, "Juniper blue - Notes".into()),
        (503, "Juniper blue - Notes".into()), (504, "Juniper portable".into()),
    ];
    let s = w.search();
    let core = s.core();
    let rows: Vec<_> = core.find("juniper").rows.into_iter().filter(|r| r.kind == Kind::Window).collect();
    assert_eq!(rows.len(), 4);
    for row in &rows {
        assert!(row.key.is_empty());
        core.pick("juniper", row, How::Enter).unwrap();
    }
    let mut ids: Vec<_> = w.doer.did.lock().unwrap().iter().map(|d| match d { Deed::SwitchTo(id) => *id, _ => panic!() }).collect();
    ids.sort();
    assert_eq!(ids, [501, 502, 503, 504]);
    assert!(!w.home.join(r"data\search-opened.bin").exists());
    w.doer.titles.lock().unwrap().clear();
    assert!(core.act(&rows[0], How::Enter).unwrap_err().contains("closed"));
    assert!(!w.host.logged("Juniper"));
    core.look_at_windows();
    assert!(!core.find("juniper").rows.iter().any(|r| r.kind == Kind::Window));
}

#[test]
fn direct_rows_keep_matching_files_and_folders() {
    let w = world();
    let folder = w.home.join(r"Workshop\drawings");
    let logo = w.put(r"Workshop\drawings\logo.ai", "");
    for name in ["index.de", "main.app", "www.example.com", "logo.ai.backup"] {
        w.put(&format!(r"Workshop\drawings\{name}"), "");
    }
    *w.doer.titles.lock().unwrap() = vec![(720, "logo.ai".into())];
    let s = w.search();
    for name in ["logo.ai", "INDEX.DE", "main.app"] {
        let r = s.core().find(name);
        assert_eq!(r.rows[0].kind, Kind::File, "{name}");
        assert!(r.rows[0].name.eq_ignore_ascii_case(name));
        assert_eq!(r.rows.iter().filter(|r| r.kind == Kind::Direct).count(), 1);
        assert_eq!(r.count, r.rows.len());
    }
    for path in [logo, folder.join("www.example.com"), folder] {
        let full = path.to_string_lossy();
        for typed in [full.to_string(), format!("\"{full}\"")] {
            let r = s.core().find(&typed);
            assert_eq!(r.rows[0].kind, Kind::Direct);
            assert!(r.rows[1..].iter().any(|r| r.path() == Some(path.as_path())), "{typed}");
        }
    }
    for typed in ["www.example.com", "www.example.com/notes", "https://www.example.com", "http://www.example.com"] {
        let r = s.core().find(typed);
        assert_eq!(r.rows[0].kind, Kind::Direct);
        if typed.ends_with("www.example.com") {
            assert!(r.rows.iter().any(|r| r.kind == Kind::File && r.name == "www.example.com"));
        }
    }
    let r = s.core().find("logo.ai");
    assert!(r.rows.iter().any(|r| r.name == "logo.ai.backup"));
    assert!(r.rows.iter().any(|r| r.kind == Kind::Window && r.name == "logo.ai"));
}

#[test]
fn administrator_launch_preserves_the_selected_start_entry() {
    use desk_search::apps::App;
    let w = world();
    for (name, id, exe) in [
        ("Developer Shell", "Tools.Developer", r"C:\Made\Shell.exe"),
        ("Other Shell", "Tools.Other", r"C:\Made\Shell.exe"),
        ("Packaged Notes", "Notes_123!App", ""),
    ] {
        w.doer.apps.lock().unwrap().push(App { name: name.into(), id: id.into(), exe: exe.into() });
    }
    w.doer.open.lock().unwrap().insert("Tools.Other".into(), 601);
    let s = w.search();
    for (name, id) in [("Developer Shell", "Tools.Developer"), ("Other Shell", "Tools.Other"), ("Packaged Notes", "Notes_123!App")] {
        let row = first(&s, name);
        s.core().act(&row, How::Admin).unwrap();
        assert_eq!(w.doer.last(), Some(Deed::Admin(format!(r"shell:AppsFolder\{id}"))));
    }
}

#[test]
fn direct_addresses_and_paths_only_open_on_enter() {
    let w = world();
    let s = w.search();
    let core = s.core();
    for (typed, deed) in [
        ("[::1]:8080", Deed::Link("http://[::1]:8080".into())),
        ("example.org/map", Deed::Link("https://example.org/map".into())),
        ("http://localhost:5000/a?q=2", Deed::Link("http://localhost:5000/a?q=2".into())),
        (r#""D:\My notes\map.txt""#, Deed::File(r"D:\My notes\map.txt".into())),
        (r"\\server\files\notes", Deed::File(r"\\server\files\notes".into())),
    ] {
        let row = first(&s, typed);
        assert!(!row.seen() && row.key.is_empty());
        assert!(core.pick(typed, &row, How::Admin).is_err());
        core.pick(typed, &row, How::Enter).unwrap();
        assert_eq!(w.doer.last(), Some(deed));
    }
    assert!(!w.home.join(r"data\search-opened.bin").exists());
    for words in ["compare.png", "report.docx", "file://server/share", "javascript:alert(1)", "A search.com", "https://", "one@example.com"] {
        assert_ne!(first(&s, words).kind, Kind::Direct);
    }
    core.act(&first(&s, r"D:\Tools\notes.exe"), How::Admin).unwrap();
    assert_eq!(w.doer.last(), Some(Deed::Admin(r"D:\Tools\notes.exe".into())));
    *w.doer.refuse.lock().unwrap() = Some("Cancelled".into());
    assert!(core.act(&first(&s, "firefox"), How::Admin).is_err());
    assert!(!w.home.join(r"data\search-opened.bin").exists());
}

#[test]
fn unaccented_words_find_the_file_and_its_parent() {
    let w = world();
    let path = w.put(r"Workshop\Zürich\café.txt", "");
    let s = w.search();
    assert_eq!(first(&s, "cafe").path(), Some(path.as_path()));
    assert_eq!(first(&s, "zurich cafe").path(), Some(path.as_path()));
}

#[test]
fn the_same_word_prefers_the_last_successful_pick_after_restart() {
    let w = world();
    let s = w.search();
    let other = first(&s, "compare");
    let chosen = s.core().find("compare").rows.into_iter().find(|r| r.near.contains("round2") && r.name == "compare.html").unwrap();
    assert_ne!(other.key, chosen.key);
    s.core().pick("compare", &chosen, How::Enter).unwrap();
    for _ in 0..5 { s.core().act(&other, How::Enter).unwrap(); }
    drop(s);
    let s = w.search();
    assert_eq!(first(&s, "COMPARE").key, chosen.key);
    assert_eq!(first(&s, "compar").key, other.key);
    s.core().pick("compare", &other, How::CopyPath).unwrap();
    assert_eq!(first(&s, "compare").key, chosen.key);
    s.core().forget().unwrap();
    assert_eq!(first(&s, "compare").key, other.key);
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
    assert!(!w.host.logged("quasar"));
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
