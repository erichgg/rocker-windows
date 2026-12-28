//! Tray tests use the real indexer and search windows, with a private catalogue and no Windows actions.
use desk_search::act::{Deed, Doer};
use desk_search::apps::{App, Picture};
use desk_search::{Config, Host, Search};
use std::{collections::HashMap, fs, path::PathBuf, sync::Arc};

struct Catalogue { root: PathBuf, dock: bool }

const DESKTOP_FILES: [&str; 3] = ["Shelf notes.txt", "Cut list.txt", "Paint colors.txt"];

impl Doer for Catalogue {
    fn apps(&self) -> Result<Vec<App>, String> {
        let mut names = vec!["Notebook", "Sketchbook", "Recorder"];
        if self.dock { names.extend(["Atlas", "Workbench", "Lantern", "Parcel"]); }
        Ok(names.into_iter().map(|name| App {
            name: name.into(), id: format!("fixture.{name}"), exe: String::new(),
        }).collect())
    }

    fn still_open(&self, hwnd: isize) -> bool { self.dock && hwnd == 7 }
    fn open_now(&self, _: &[App]) -> HashMap<String, isize> {
        if self.dock { HashMap::from([("fixture.Notebook".into(), 7)]) } else { HashMap::new() }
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
    fn recent_files(&self, app: &str) -> Vec<PathBuf> {
        if self.dock && app == "fixture.Notebook" { DESKTOP_FILES.map(|file| self.root.join(file)).into() }
        else { Vec::new() }
    }
    fn run(&self, _: &Deed) -> Result<(), String> { Err("External actions are off in this test".into()) }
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

pub(super) fn start(folder: PathBuf, host: Arc<dyn Host>) -> Search {
    let fixture = config(folder);
    let dock = std::env::var("DESK_TEST_NAME").as_deref() == Ok("soldock");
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
    let search = Search::start_with(fixture, host, Arc::new(Catalogue { root, dock }));
    Search::warm_up();
    search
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
