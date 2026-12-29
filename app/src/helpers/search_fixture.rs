//! Tray tests use the real indexer and search windows, with a private catalogue and no Windows actions.
use desk_search::act::{Deed, Doer};
use desk_search::apps::{App, Picture};
use desk_search::{Config, Host, Search};
use std::{collections::HashMap, fs, path::PathBuf, sync::Arc};

struct Catalogue { root: PathBuf, dock: bool }

const DESKTOP_FILES: [&str; 3] = ["Shelf notes.txt", "Cut list.txt", "Paint colors.txt"];

fn record_action(home: &std::path::Path, action: &str) {
    use std::io::Write;
    if std::env::var_os("DESK_TEST_PICKER_ACTIONS").is_some()
        && let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(home.join("test-actions.txt"))
    {
        let _ = writeln!(f, "{action}");
    }
}

impl Catalogue {
    /// A test can open and close Notebook with this file.
    fn notebook_open(&self) -> bool { self.dock || self.root.parent().is_some_and(|p| p.join("notebook-open").exists()) }
}

// Wait for the screenshot, with a deadline in case the test stops early.
fn hold(path: &std::path::Path) {
    for _ in 0..1500 {
        if !path.exists() { break; }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

impl Doer for Catalogue {
    fn before_names(&self) {
        hold(&self.root.join("delay-names"));
    }

    fn apps(&self) -> Result<Vec<App>, String> {
        if self.root.join("delay-apps").exists() {
            hold(&self.root.join("delay-apps"));
            if self.root.join("fail-apps").exists() { return Err("Test catalogue unavailable".into()); }
        }
        let mut names = vec!["Notebook", "Sketchbook", "Recorder"];
        if self.dock { names.extend(["Atlas", "Workbench", "Lantern", "Parcel"]); }
        let swapped = self.root.parent().is_some_and(|home| home.join("replace-recorder").is_file());
        Ok(names.into_iter().map(|name| App {
            name: name.into(),
            id: if swapped && name == "Recorder" { "fixture.Replacement".into() } else { format!("fixture.{name}") },
            exe: String::new(),
        }).collect())
    }

    fn still_open(&self, hwnd: isize) -> bool { self.notebook_open() && hwnd == 7 }
    fn open_now(&self, apps: &[App]) -> HashMap<String, isize> {
        #[cfg(test)]
        if self.root.join("slow-window-list").exists() {
            std::thread::sleep(std::time::Duration::from_millis(750));
        }
        if apps.iter().any(|app| app.id == "fixture.Replacement") {
            let _ = fs::write(self.root.parent().unwrap().join("replaced-recorder"), b"yes");
        }
        if self.notebook_open() { HashMap::from([("fixture.Notebook".into(), 7)]) } else { HashMap::new() }
    }
    fn icon(&self, id: &str, px: u32) -> Option<Picture> {
        if !self.dock { return None; }
        let ink = match id.strip_prefix("fixture.")? {
            "Notebook" => [94, 199, 231, 255], "Sketchbook" => [213, 139, 248, 255], "Recorder" => [252, 125, 104, 255],
            "Atlas" => [144, 222, 172, 255], "Workbench" => [253, 184, 95, 255], "Lantern" => [255, 232, 150, 255],
            "Parcel" => [158, 159, 241, 255], _ => return None,
        };
        let pixels = (0..px).flat_map(|y| (0..px).flat_map(move |x| {
            let (u, v) = (x * 16 / px, y * 16 / px);
            if !(2..=13).contains(&u) || !(1..=14).contains(&v) { [0; 4] }
            else if (5..=10).contains(&u) && matches!(v, 5 | 8 | 11) { [27, 27, 31, 255] }
            else { ink }
        })).collect();
        Some(Picture { wide: px, tall: px, pixels })
    }
    fn recent_files(&self, app: &str) -> Result<Vec<PathBuf>, ()> {
        if let Some(home) = self.root.parent().filter(|p| p.join("delay-recent").exists()) {
            use std::io::Write;
            if let Ok(mut calls) = fs::OpenOptions::new().create(true).append(true).open(home.join("recent-calls")) {
                let _ = writeln!(calls, "{app}");
            }
            if app == "fixture.Notebook" {
                if std::env::var_os("DESK_TEST_WAITS").is_some() {
                    hold(&home.join("delay-recent"));
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(6500));
                }
            }
        }
        if self.root.join("fail-recent").exists() { return Err(()); }
        Ok(if self.dock && app == "fixture.Notebook" { DESKTOP_FILES.map(|file| self.root.join(file)).into() }
        else { Vec::new() })
    }
    fn power(&self, action: desk_search::start::Power) -> Result<(), String> {
        record_action(self.root.parent().unwrap(), action.name());
        Err("Power actions aren’t available in this session.".into())
    }
    fn run(&self, deed: &Deed) -> Result<(), String> {
        record_action(self.root.parent().unwrap(), match deed {
            Deed::App(id) if id == "fixture.Sketchbook" => "sketchbook",
            Deed::SwitchTo(7) => "notebook",
            Deed::App(id) if id == "fixture.Replacement" => "replacement",
            _ => "other",
        });
        if matches!(deed, Deed::App(id) if id == "fixture.Sketchbook") {
            let _ = fs::write(self.root.parent().unwrap().join("opened-sketchbook"), "yes");
        }
        let notebook = match deed {
            Deed::SwitchTo(7) => Some("switched"),
            Deed::App(id) if id == "fixture.Notebook" => Some("started"),
            _ => None,
        };
        if let Some(how) = notebook {
            let home = self.root.parent().unwrap();
            let _ = fs::write(home.join("ran-notebook"), how);
            // Stand in for a launch waiting on a Windows question.
            for _ in 0..250 {
                if !home.join("hold-notebook").exists() { break; }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        Err("External actions are off in this test".into())
    }
}

fn config(folder: PathBuf) -> Config {
    let root = folder.join("search-fixtures");
    // A failed setup must never fall back to the user's profile.
    let roots = match fs::create_dir_all(&root).and_then(|_| {
        fs::OpenOptions::new().create(true).append(true).open(root.join("Shelf plan.txt"))
    }) {
        Ok(_) => vec![root],
        Err(_) => vec![],
    };
    Config { home: folder.clone(), folder, roots, t3: None }
}

pub(crate) fn start(folder: PathBuf, host: Arc<dyn Host>) -> Search {
    let fixture = config(folder);
    let dock = fixture.folder.join("dock-fixture.txt").is_file();
    let root = fixture.folder.join("search-fixtures");
    if dock {
        for file in DESKTOP_FILES.into_iter().chain(["notch-test.png", "note-standing.txt", "notched brackets.txt"]) {
            let _ = fs::write(root.join(file), "A fixture file for the hidden Start and search test.");
        }
        let history = fixture.folder.join(desk_search::used::FILE);
        let mut used = desk_search::used::Used::load(history);
        for (i, name) in DESKTOP_FILES.into_iter().chain(["Shelf plan.txt"]).enumerate() {
            let _ = used.opened(&format!("file:{}", root.join(name).display()), desk_search::used::now().saturating_sub(i as u64 * 3600));
        }
    }
    if dock && fixture.folder.join("late-start-test").is_file() {
        desk_search::stage::prepare(std::time::Duration::from_secs(12));
    }
    let search = Search::start_with(fixture, host, Arc::new(Catalogue { root, dock }));
    Search::warm_up();
    search
}

/// Only for the hidden two-process walkthrough. Record a match against a
/// known sample, never the text or image. Neither method uses Windows input.
pub(crate) fn history(folder: &std::path::Path, log: Arc<dyn desk_clipboard::Host>) -> desk_clipboard::Clipboard {
    use desk_clipboard::{Clipboard, board::{Copied, Raw, What}, picture::{Picture, to_png}, win::{Back, now}};
    // The second picture's red, which Windows' own kind keeps in the last of the three places.
    const OTHER: [u8; 4] = [201, 90, 40, 255];
    struct Sample(PathBuf);
    impl desk_clipboard::Doer for Sample {
        fn before_preview(&self) -> bool {
            if self.0.join("delay-picture").exists() { std::thread::sleep(std::time::Duration::from_secs(3)); }
            !self.0.join("fail-picture").exists()
        }
        fn put(&self, back: Back) -> Result<(), String> {
            let result = match back.text.as_deref() {
                Some("Shelf dimensions") if back.html.is_some() => "rich",
                Some("Shelf dimensions") => "plain",
                Some("Paint samples") => "paint",
                _ if back.png.is_some() && back.dib.as_ref().is_some_and(|d| d.windows(3).any(|c| c == [OTHER[2], OTHER[1], OTHER[0]])) => "other-picture",
                _ if back.png.is_some() && back.dib.is_some() => "picture",
                _ => return Err("Unexpected fixture".into()),
            };
            record_action(self.0.parent().unwrap(), result);
            std::fs::write(self.0.join("put.txt"), result).map_err(|e| e.to_string())
        }
        fn paste(&self, _: isize) -> Result<(), String> {
            let _ = std::fs::write(self.0.join("paste.txt"), "unexpected");
            Err("Paste disabled in this test".into())
        }
        fn turn(&self, _: bool) {}
    }
    let clips = Clipboard::with_doer(folder, log, Arc::new(Sample(folder.to_owned())));
    clips.turn(true);
    let keeper = &clips.core().keeper;
    if folder.parent().is_some_and(|p| p.join("long-history").exists()) {
        for i in (1..=50).rev() {
            let what = What::Text { text: format!("Workshop sample {i:02}"), rich: [None, None] };
            keeper.copied(Copied { what, from: None, when: now() - 120 - i * 60 });
        }
    }
    // The same words and age as the picture below, and another picture.
    if folder.parent().is_some_and(|p| p.join("two-pictures").exists()) {
        let other = Picture { wide: 160, tall: 90, dots: OTHER.repeat(160 * 90) };
        keeper.copied(Copied { what: What::Picture(Raw::Png(to_png(&other).unwrap())), from: None, when: now() - 120 });
    }
    // The page's own pictures need words worth reading. Oldest first, one a block, and a picture if there is one.
    let own = folder.parent().and_then(|p| Some((fs::read_to_string(p.join("picture-clips.txt")).ok()?, fs::read(p.join("picture-clip.png")).ok())));
    if let Some((words, picture)) = own {
        let blocks: Vec<&str> = words.split("\n--\n").collect();
        for (i, text) in blocks.iter().enumerate() {
            let age = (blocks.len() - 1 - i) as u64;
            if age == 0 && let Some(png) = &picture {
                keeper.copied(Copied { what: What::Picture(Raw::Png(png.clone())), from: None, when: now() - 60 });
            }
            keeper.copied(Copied { what: What::Text { text: text.trim().into(), rich: [None, None] }, from: None, when: now() - age * age * 170 });
        }
        keeper.finish();
        return clips;
    }
    let image = Picture { wide: 160, tall: 90, dots: [61, 182, 160, 255].repeat(160 * 90) };
    for (age, what) in [
        (120, What::Picture(Raw::Png(to_png(&image).unwrap()))),
        (60, What::Text { text: "Paint samples".into(), rich: [None, None] }),
        (0, What::Text { text: "Shelf dimensions".into(), rich: [Some(b"<b>Shelf dimensions</b>".to_vec()), None] }),
    ] {
        keeper.copied(Copied { what, from: None, when: now() - age });
    }
    keeper.finish();
    clips
}

pub(crate) fn check(folder: PathBuf) -> i32 {
    let fixture = config(folder);
    let Some(root) = fixture.roots.first() else {
        eprintln!("FAILED  couldn't set up the search fixture");
        return 1;
    };
    let index = desk_search::watch::read_now(&fixture.roots);
    if index.find(&root.join("Shelf plan.txt")).is_some()
        && desk_search::sums::work_out("12.5% of 840").is_some_and(|s| s.answer == "105")
    {
        println!("ok  Search fixture file and calculation");
        return 0;
    }
    eprintln!("FAILED  search fixture file or calculation");
    1
}
