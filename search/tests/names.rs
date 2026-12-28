//! The list of names stays right, on made-up folders.

#[path = "../src/bin/try_search/made.rs"]
mod made;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use desk_search::watch::Watch;
use made::{EMOJI, HEBREW, LONG, World};

struct List {
    world: World,
    watch: Watch,
    log: Arc<Mutex<Vec<String>>>,
}

fn start(world: World) -> List {
    let log: Arc<Mutex<Vec<String>>> = Arc::default();
    let theirs = log.clone();
    let c = world.config();
    let watch = Watch::start(&c.roots, c.folder.join("search-names.bin"), Arc::new(move |l: &str| theirs.lock().unwrap().push(l.into())));
    watch.settled();
    List { world, watch, log }
}

impl List {
    fn has(&self, path: &str) -> bool {
        self.watch.shared.names().find(&self.world.home.join(path)).is_some()
    }

    #[track_caller]
    /// Without asking it to hurry: how long until this is so.
    fn soon(&self, what: impl Fn(&List) -> bool) -> Duration {
        let from = Instant::now();
        while !what(self) {
            assert!(from.elapsed() < Duration::from_secs(2), "not within two seconds; log: {:?}", self.log.lock().unwrap());
            std::thread::sleep(Duration::from_millis(5));
        }
        from.elapsed()
    }

    fn logged(&self, text: &str) -> bool {
        self.log.lock().unwrap().iter().any(|l| l.contains(text))
    }

    /// Everything on the disk is on the list, and nothing else is.
    #[track_caller]
    fn is_right(&self) {
        fn walk(folder: &Path, out: &mut Vec<PathBuf>) {
            for e in fs::read_dir(folder).unwrap().flatten() {
                let dir = e.file_type().unwrap().is_dir();
                if dir && desk_search::names::skipped(&e.file_name().to_string_lossy()) {
                    continue;
                }
                out.push(e.path());
                if dir {
                    walk(&e.path(), out);
                }
            }
        }
        let mut disk = Vec::new();
        for r in self.world.config().roots.iter().filter(|r| r.is_dir()) {
            disk.push(r.clone());
            walk(r, &mut disk);
        }
        let names = self.watch.shared.names();
        let mut list: Vec<PathBuf> = (0..names.end()).filter(|&i| names.get(i).is_some() && names.is_here(names.root_of(i))).map(|i| names.path(i)).collect();
        list.sort();
        let missing: Vec<_> = disk.iter().filter(|p| list.binary_search(p).is_err()).take(5).collect();
        let extra: Vec<_> = list.iter().filter(|p| !p.exists()).take(5).collect();
        let twice = list.windows(2).find(|w| w[0] == w[1]);
        assert!(list.len() == disk.len() && missing.is_empty() && extra.is_empty() && twice.is_none(), "list {} disk {}, missing {missing:#?}, extra {extra:#?}, twice {twice:?}", list.len(), disk.len());
    }
}

#[test]
fn everything_is_read_and_only_what_should_be() {
    let l = start(World::new());
    l.is_right();
    for name in [LONG, HEBREW, EMOJI] {
        assert!(l.has(&format!(r"Household\Notes\{name}")), "{name}");
    }
    assert!(l.has(r"Workshop\weather-wall\wall.py") && !l.has(r"Workshop\weather-wall\node_modules") && !l.has(r"Workshop\weather-wall\.git"));
}

#[test]
fn made_renamed_and_deleted_show_up_within_two_seconds() {
    let l = start(World::new());
    l.world.put(r"Downloads\fresh.txt", "x");
    l.soon(|l| l.has(r"Downloads\fresh.txt"));
    fs::rename(l.world.home.join(r"Downloads\fresh.txt"), l.world.home.join(r"Downloads\Stale.txt")).unwrap();
    l.soon(|l| l.has(r"Downloads\Stale.txt") && !l.has(r"Downloads\fresh.txt"));
    // Only the capitals.
    fs::rename(l.world.home.join(r"Downloads\Stale.txt"), l.world.home.join(r"Downloads\STALE.txt")).unwrap();
    l.soon(|l| {
        let n = l.watch.shared.names();
        n.find(&l.world.home.join(r"Downloads\stale.txt")).is_some_and(|i| n.name(i) == "STALE.txt")
    });
    fs::remove_file(l.world.home.join(r"Downloads\STALE.txt")).unwrap();
    l.soon(|l| !l.has(r"Downloads\STALE.txt"));
    // A whole folder, moved from one of his folders to another, and back out of sight.
    fs::rename(l.world.home.join(r"Workshop\harbor-map"), l.world.home.join(r"Household\harbor-map")).unwrap();
    l.soon(|l| l.has(r"Household\harbor-map\app\src\main.rs") && !l.has(r"Workshop\harbor-map"));
    fs::rename(l.world.home.join(r"Household\harbor-map"), l.world.home.join("elsewhere")).unwrap();
    l.soon(|l| !l.has(r"Household\harbor-map"));
    fs::rename(l.world.home.join("elsewhere"), l.world.home.join(r"Workshop\harbor-map")).unwrap();
    l.soon(|l| l.has(r"Workshop\harbor-map\app\src\main.rs"));
    l.watch.settled();
    l.is_right();
}

#[test]
fn thousands_at_once_still_end_up_right() {
    let l = start(World::new());
    let burst = l.world.home.join(r"Downloads\burst");
    for d in 0..20 {
        fs::create_dir_all(burst.join(format!("{d}"))).unwrap();
        for f in 0..150 {
            fs::write(burst.join(format!(r"{d}\a file with quite a long name so the list of changes overflows {f}.txt")), "").unwrap();
        }
    }
    fs::remove_dir_all(burst.join("7")).unwrap();
    fs::rename(burst.join("8"), burst.join("eight")).unwrap();
    // Twice, since what overflowed is read again after.
    l.watch.settled();
    l.watch.settled();
    l.is_right();
}

#[test]
fn it_starts_from_the_saved_list_and_catches_up() {
    let l = start(World::new());
    let List { world, watch, .. } = l;
    drop(watch);
    world.put(r"Downloads\while it was off.txt", "x");
    fs::remove_file(world.home.join(r"Household\Money\budget 2027.xlsx")).unwrap();
    let c = world.config();
    let watch = Watch::start(&c.roots, c.folder.join("search-names.bin"), Arc::new(|_: &str| {}));
    let from = Instant::now();
    while watch.shared.names().len() < 20 {
        assert!(from.elapsed() < Duration::from_secs(2), "the saved list is never empty");
        std::thread::sleep(Duration::from_millis(1));
    }
    watch.settled();
    let l = List { world, watch, log: Arc::default() };
    l.is_right();
    // A damaged one is made again.
    let List { world, watch, .. } = l;
    drop(watch);
    let saved = world.config().folder.join("search-names.bin");
    let mut bytes = fs::read(&saved).unwrap();
    let half = bytes.len() / 2;
    bytes.truncate(half);
    fs::write(&saved, bytes).unwrap();
    let l = start(world);
    l.is_right();
    assert!(l.logged("can't be used"), "{:?}", l.log.lock().unwrap());
}

#[test]
fn a_folder_it_cant_read_is_only_skipped() {
    let world = World::new();
    let shut = world.home.join(r"Household\Money");
    let allow = |on: bool| {
        let who = format!("{}:(OI)(CI)(RX)", std::env::var("USERNAME").unwrap());
        let how: &[&str] = if on { &["/remove:d", who.split(':').next().unwrap()] } else { &["/deny", &who] };
        assert!(Command::new("icacls").arg(&shut).args(how).output().unwrap().status.success());
    };
    allow(false);
    let l = start(world);
    let (denied, others, logged) = (l.watch.shared.denied(), l.has(r"Household\Travel\packing list.txt"), l.logged("FAILED to read"));
    allow(true);
    assert!(denied == 1 && others && logged, "{denied} {others} {logged}");
}

#[test]
fn a_drive_that_goes_away_and_comes_back() {
    // A drive letter for a made-up folder, which is as close as this gets without a real one.
    let world = World::new();
    let letter = (b'M'..=b'Z').rev().map(|c| format!("{}:", c as char)).find(|d| !Path::new(&format!(r"{d}\")).exists()).unwrap();
    let subst = |args: &[&str]| assert!(Command::new("subst").args(args).output().unwrap().status.success());
    let folder = world.home.join("stick");
    fs::create_dir_all(folder.join("Things")).unwrap();
    fs::write(folder.join(r"Things\on the stick.txt"), "x").unwrap();
    subst(&[&letter, folder.to_str().unwrap()]);
    let root = PathBuf::from(format!(r"{letter}\Things"));
    let watch = Watch::start(&[root.clone(), world.home.join("Household")], world.home.join(r"data\n.bin"), Arc::new(|_: &str| {}));
    watch.settled();
    let has = |w: &Watch| w.shared.names().find(&root.join("on the stick.txt")).is_some() && w.shared.names().is_here(0);
    let before = has(&watch);
    drop(watch);
    subst(&[&letter, "/d"]);
    let watch = Watch::start(&[root.clone(), world.home.join("Household")], world.home.join(r"data\n.bin"), Arc::new(|_: &str| {}));
    watch.settled();
    let (gone, others) = (!has(&watch), watch.shared.names().find(&world.home.join(r"Household\Travel\packing list.txt")).is_some());
    subst(&[&letter, folder.to_str().unwrap()]);
    watch.try_again();
    watch.settled();
    let back = has(&watch);
    drop(watch);
    subst(&[&letter, "/d"]);
    assert!(before && gone && others && back, "{before} {gone} {others} {back}");
}
