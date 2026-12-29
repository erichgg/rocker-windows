//! Made-up folders, apps, and a stand-in for Windows, so nothing real is read, opened, or shown.

#![allow(dead_code)] // each program that uses this uses a different part

use std::collections::HashMap;
use std::ffi::{CString, c_char, c_int, c_void};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use desk_search::act::{Deed, Doer};
use desk_search::apps::{App, Picture};
use desk_search::{Config, Host, Memory, Search, Thing};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{s, w};

pub const LONG: &str = "Minutes of the spring planning meeting with every note, correction, photograph, and seating chart from all four of the working groups, final version 12 (copy).txt";
pub const HEBREW: &str = "תוכנית הטיול לקיץ.txt";
pub const ARABIC: &str = "خطة السفر 2026.txt";
pub const EMOJI: &str = "🎂 birthday list 🎈🎉.txt";

const FILES: &[(&str, &str)] = &[
    (r"Workshop\harbor-map\README.md", "# Harbor map\n\nA tide map for small boats, drawn from the public tables.\n\n- `app/`: the program\n- `design/`: every page that was tried, and the one that was picked\n- `data/`: tables, one file for each harbor\n\nBuild it with `cargo build`, and open `design/pick.html` to see how it got here."),
    (r"Workshop\harbor-map\design\tides\compare.html", "<html><head><title>Tides: A or B</title><style>b{}</style></head><body><h1>Tides: A or B</h1><p>Pick A or B.</p><p>Recommended: B. It shows the next six hours in one picture, and it reads the same at arm's length.</p><p>A is the safer choice if you mostly want a table. Click any picture to use it.</p><h2>A. The table</h2><p>One row for each harbor, with the next high and low water.</p><h2>B. The picture</h2><p>The day as one curve, with now marked on it.</p></body></html>"),
    (r"Workshop\harbor-map\design\tides\a.html", "<p>A</p>"),
    (r"Workshop\harbor-map\design\tides\b.html", "<p>B</p>"),
    (r"Workshop\harbor-map\design\round2\ui\compare.html", "<title>Round two</title><p>Both again, with the wider chart.</p>"),
    (r"Workshop\harbor-map\design\pick.html", "<p>Pick one.</p>"),
    (r"Workshop\harbor-map\design\brand\sheet.svg", "<svg xmlns='http://www.w3.org/2000/svg'/>"),
    (r"Workshop\harbor-map\app\src\main.rs", "fn main() {\n    println!(\"high water\");\n}\n"),
    (r"Workshop\harbor-map\app\src\tides.rs", "pub fn next() {}\n"),
    (r"Workshop\harbor-map\app\Cargo.toml", "[package]\nname = \"harbor-map\"\n"),
    (r"Workshop\harbor-map\data\harbors.json", "{\"harbors\": []}"),
    (r"Workshop\paper-lantern\README.md", "# Paper lantern"),
    (r"Workshop\paper-lantern\PLAN.md", "# Plan\n\n1. Fold\n2. Glue"),
    (r"Workshop\weather-wall\README.md", "# Weather wall"),
    (r"Workshop\weather-wall\healthcheck.pyw", "print('ok')"),
    (r"Workshop\weather-wall\wall.py", "pass"),
    (r"Workshop\weather-wall\node_modules\compare\compare.js", "// not listed"),
    (r"Workshop\weather-wall\target\debug\compare.txt", "not listed"),
    (r"Workshop\weather-wall\.git\compare", "not listed"),
    (r"Workshop\recipe-box\registry.json", "{}"),
    (r"Workshop\recipe-box\shot.mjs", "export {}"),
    (r"Workshop\recipe-box\design.md", "# Design"),
    (r"Household\Travel\Lisbon itinerary.md", "# Lisbon\n\nDay one: the river, then the tiles."),
    (r"Household\Travel\packing list.txt", "socks\nadapter\ncharger"),
    (r"Household\Money\budget 2027.xlsx", "x"),
    (r"Household\Money\invoice 0412.pdf", "x"),
    (r"Household\Home\boiler manual.pdf", "x"),
    (r"Archives\2026-11\harbor-map-old\compare.html", "<p>The old one.</p>"),
    (r"Archives\2026-11\holiday photos.zip", "x"),
    (r"Shared\Documents\cover letter.docx", "x"),
    (r"Shared\Documents\resume.docx", "x"),
    (r"Downloads\setup-lantern-3.2.exe", "x"),
    (r"Downloads\quarterly report.pdf", "x"),
    (r"Downloads\notes.txt", ""),
];

const APPS: &[(&str, bool)] = &[
    ("Blender 5.1", false), ("Calculator", false), ("Character Map", false), ("Control Panel", false), ("Discord", true), ("Docker Desktop", false),
    ("File Explorer", false), ("Firefox", true), ("Git Bash", false), ("Google Chrome", false), ("Microsoft Edge", false), ("Microsoft Store", false),
    ("Notepad", false), ("Obsidian", false), ("Ollama", true), ("Paint", false), ("Photos", false), ("Proton Drive", false), ("Registry Editor", false),
    ("ShareX", true), ("Snipping Tool", false), ("Spotify", false), ("Steam", true), ("T3 Code (Beta)", true), ("Task Manager", false),
    ("Terminal", false), ("Uninstall", false), ("Visual Studio Code", false), ("Windows PowerShell", false),
];

pub fn apps() -> Vec<App> {
    APPS.iter().map(|(n, _)| App { name: (*n).into(), id: id(n), exe: format!(r"C:\Made\{n}.exe") }).collect()
}

pub fn id(app: &str) -> String {
    format!("Made.{}", app.replace(' ', ""))
}

/// Writes down what would have happened.
pub struct Stand {
    pub did: Mutex<Vec<Deed>>,
    pub apps: Mutex<Vec<App>>,
    pub open: Mutex<HashMap<String, isize>>,
    pub titles: Mutex<Vec<(isize, String)>>,
    /// What Windows says instead of doing it.
    pub refuse: Mutex<Option<String>>,
    /// Windows is taking its time.
    pub hold: AtomicBool,
    pub hold_recent: AtomicBool,
}

impl Stand {
    pub fn last(&self) -> Option<Deed> {
        self.did.lock().unwrap().last().cloned()
    }
}

impl Doer for Stand {
    fn recent_files(&self, _: &str) -> Result<Vec<PathBuf>, ()> {
        while self.hold_recent.load(Relaxed) { std::thread::sleep(std::time::Duration::from_millis(5)); }
        if self.refuse.lock().unwrap().as_deref() == Some("recent") { Err(()) } else { Ok(Vec::new()) }
    }

    fn run(&self, deed: &Deed) -> Result<(), String> {
        if let Some(e) = &*self.refuse.lock().unwrap() {
            return Err(e.clone());
        }
        self.did.lock().unwrap().push(deed.clone());
        while self.hold.load(Relaxed) { std::thread::sleep(std::time::Duration::from_millis(5)); }
        self.refuse.lock().unwrap().clone().map_or(Ok(()), Err)
    }

    fn still_open(&self, window: isize) -> bool {
        self.open.lock().unwrap().values().any(|w| *w == window) || self.titles.lock().unwrap().iter().any(|(id, _)| *id == window)
    }

    fn apps(&self) -> Result<Vec<App>, String> {
        Ok(self.apps.lock().unwrap().clone())
    }

    fn open_now(&self, _: &[App]) -> HashMap<String, isize> {
        self.open.lock().unwrap().clone()
    }

    fn open_windows(&self, apps: &[App]) -> desk_search::act::Windows {
        let apps = self.open_now(apps).into_iter().map(|(id, hwnd)| (id, (hwnd, 1))).collect();
        desk_search::act::Windows { apps, titles: self.titles.lock().unwrap().clone() }
    }

    fn icon(&self, app: &str, px: u32) -> Option<Picture> {
        let n = app.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
        let colour = [60 + (n % 160) as u8, 70 + (n / 160 % 150) as u8, 90 + (n / 24000 % 150) as u8];
        let (size, round) = (px as f32, px as f32 * 0.24);
        let mut pixels = Vec::with_capacity((px * px * 4) as usize);
        for i in 0..px * px {
            let (x, y) = ((i % px) as f32 + 0.5, (i / px) as f32 + 0.5);
            let far = |v: f32| (round - v).max(v - (size - round)).max(0.0);
            let a = (round - far(x).hypot(far(y)) + 0.5).clamp(0.0, 1.0);
            let dot = (size * 0.22 - (x - size / 2.0).hypot(y - size / 2.0) + 0.5).clamp(0.0, 1.0);
            pixels.extend(colour.map(|c| ((c as f32 + (255.0 - c as f32) * dot) * a) as u8));
            pixels.push((a * 255.0) as u8);
        }
        Some(Picture { wide: px, tall: px, pixels })
    }
}

/// Stands in for Desk Control.
#[derive(Default)]
pub struct Desk {
    pub log: Mutex<Vec<String>>,
    pub ran: Mutex<Vec<String>>,
}

impl Desk {
    pub fn logged(&self, text: &str) -> bool {
        self.log.lock().unwrap().iter().any(|l| l.contains(text))
    }
}

impl Host for Desk {
    fn log(&self, line: &str) {
        self.log.lock().unwrap().push(line.into());
    }

    fn things(&self) -> Vec<Thing> {
        let thing = |id: &str, name: &str, near: &str, verb: &str, words: &str, icon: &str, colour, memory| Thing {
            id: id.into(),
            name: name.into(),
            near: near.into(),
            verb: verb.into(),
            words: words.into(),
            icon: icon.into(),
            colour,
            memory,
        };
        let look = |n: &str, c: [u8; 3]| thing(&format!("look:{n}"), &format!("{n} look"), "Rocker", "Put on", "lights colour rgb", "palette", Some(c), false);
        vec![
            thing("settings", "Settings", "Rocker", "Open", "rocker preferences", "settings", None, false),
            thing("memory", "What's eating memory", "This PC", "Show", "ram slow leak task manager processes using", "memory-stick", None, true),
            thing("off", "Lights off", "Rocker", "Turn off", "rgb dark keyboard turn", "lightbulb-off", None, false),
            look("Everyday", [0, 0xDC, 0xFF]),
            look("Evening", [0xB5, 0x97, 0x6B]),
            look("Gaming", [0, 0xDC, 0xFF]),
            look("Violet", [0x7B, 0x3D, 0xFF]),
        ]
    }

    fn run(&self, id: &str) -> Result<(), String> {
        if id == "off" {
            return Err("the keyboard isn't plugged in".into());
        }
        self.ran.lock().unwrap().push(id.into());
        Ok(())
    }

    fn memory(&self) -> Option<Memory> {
        let apps = [("T3 Code", 7230), ("Firefox", 4810), ("Memory Compression", 1920), ("Discord", 1130), ("Steam", 640), ("Desktop Window Manager", 310), ("File Explorer", 260), ("Obsidian", 180)];
        Some(Memory { apps: apps.map(|(n, m)| (n.to_owned(), m)).to_vec(), in_use: "20.8 of 31.7 GB".into() })
    }
}

/// A made-up user folder that's deleted at the end.
pub struct World {
    pub home: PathBuf,
    pub host: Arc<Desk>,
    pub doer: Arc<Stand>,
}

impl World {
    pub fn new() -> World {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let home = std::env::temp_dir().join(format!("desk-search-{}-{}", std::process::id(), NEXT.fetch_add(1, Relaxed)));
        fs::create_dir_all(home.join("data")).unwrap();
        let open = APPS.iter().enumerate().filter(|(_, a)| a.1).map(|(i, a)| (id(a.0), 100 + i as isize)).collect();
        let doer = Stand { did: Mutex::default(), apps: Mutex::new(apps()), open: Mutex::new(open), titles: Mutex::default(), refuse: Mutex::default(), hold: AtomicBool::new(false), hold_recent: AtomicBool::new(false) };
        let world = World { home, host: Arc::default(), doer: Arc::new(doer) };
        for empty in ["Reading Room", "Videos", "Music"] {
            fs::create_dir_all(world.home.join(empty)).unwrap();
        }
        for (path, text) in FILES {
            world.put(path, text);
        }
        world.put(&format!(r"Household\Notes\{LONG}"), "It starts at nine.");
        world.put(&format!(r"Household\Notes\{HEBREW}"), "יום ראשון: הנהר, ואז השוק.");
        world.put(&format!(r"Household\Notes\{ARABIC}"), "اليوم الأول: النهر.");
        world.put(&format!(r"Household\Notes\{EMOJI}"), "cake 🍰\ncandles 🕯️\nballoons 🎈");
        for at in [r"Workshop\harbor-map\design\tides\compare.png", r"Workshop\harbor-map\design\round2\ui\compare.png"] {
            fs::write(world.home.join(at), drawing()).unwrap();
        }
        world
    }

    pub fn put(&self, path: &str, text: &str) -> PathBuf {
        let to = self.home.join(path);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::write(&to, text).unwrap();
        to
    }

    pub fn config(&self) -> Config {
        let roots = ["Workshop", "Household", "Archives", "Reading Room", "Shared", "Downloads", "Videos", "Music"].map(|r| self.home.join(r));
        Config { folder: self.home.join("data"), roots: roots.into(), home: self.home.clone(), t3: Some(self.home.join("t3")) }
    }

    /// Started, and finished reading.
    pub fn search(&self) -> Search {
        let search = Search::start_with(self.config(), self.host.clone(), self.doer.clone());
        search.core().watch.settled();
        search.core().refresh_now();
        search
    }

    /// The parts of T3 Code's database that are read, with these projects, each with a chat unless its name is empty.
    pub fn with_t3(self, projects: &[&str]) -> World {
        let folder = self.home.join("t3");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("environment-id"), "made-place\n").unwrap();
        let mut sql = String::from(
            "CREATE TABLE projection_projects(project_id, title, deleted_at, archived_at);
             CREATE TABLE orchestration_v2_projection_threads(thread_id, project_id, updated_at, deleted_at, archived_at, payload_json);",
        );
        for (i, p) in projects.iter().enumerate() {
            sql += &format!("INSERT INTO projection_projects VALUES({i}, '{p}', NULL, NULL);
                INSERT INTO orchestration_v2_projection_threads VALUES('old-{i}', {i}, 1, NULL, NULL, '{{}}'), ('new-{i}', {i}, 2, NULL, NULL, '{{}}'),
                ('child-{i}', {i}, 3, NULL, NULL, '{{\"lineage\":{{\"parentThreadId\":\"new-{i}\"}}}}'), ('gone-{i}', {i}, 4, 'x', NULL, '{{}}');");
        }
        // The last one's chat has a zero byte in its ID, so what's before it could be another chat's.
        sql += "INSERT INTO projection_projects VALUES(99, 'thrown-away', 'x', NULL), (98, 'quarry-ledger', NULL, NULL);
            INSERT INTO orchestration_v2_projection_threads VALUES('new-0' || char(0) || 'more', 98, 1, NULL, NULL, '{}');";
        write_database(&folder.join("statev2.sqlite"), &sql);
        self
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.home);
    }
}

fn write_database(file: &Path, sql: &str) {
    type Open = unsafe extern "C" fn(*const c_char, *mut *mut c_void) -> c_int;
    type Exec = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_void, *const c_void, *const c_void) -> c_int;
    type Close = unsafe extern "C" fn(*mut c_void) -> c_int;
    let (path, sql) = (CString::new(file.to_str().unwrap()).unwrap(), CString::new(sql).unwrap());
    unsafe {
        let library = LoadLibraryExW(w!("winsqlite3.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).unwrap();
        let open: Open = std::mem::transmute(GetProcAddress(library, s!("sqlite3_open")).unwrap());
        let exec: Exec = std::mem::transmute(GetProcAddress(library, s!("sqlite3_exec")).unwrap());
        let close: Close = std::mem::transmute(GetProcAddress(library, s!("sqlite3_close")).unwrap());
        let (mut db, none) = (std::ptr::null_mut(), std::ptr::null());
        assert_eq!(open(path.as_ptr(), &mut db), 0);
        assert_eq!(exec(db, sql.as_ptr(), none, none, none), 0);
        close(db);
    }
}

/// A picture that looks like a page with a chart on it.
fn drawing() -> Vec<u8> {
    let (wide, tall) = (900usize, 600usize);
    let mut px = vec![0xF6u8; wide * tall * 3];
    let mut fill = |x: usize, y: usize, w: usize, h: usize, c: [u8; 3]| {
        for row in y..(y + h).min(tall) {
            for col in x..(x + w).min(wide) {
                px[(row * wide + col) * 3..][..3].copy_from_slice(&c);
            }
        }
    };
    fill(40, 36, 330, 26, [0x22, 0x24, 0x2A]);
    fill(40, 78, 610, 12, [0x9A, 0x9C, 0xA4]);
    fill(40, 98, 540, 12, [0x9A, 0x9C, 0xA4]);
    fill(40, 140, 820, 420, [0x16, 0x17, 0x1B]);
    for i in 0..60 {
        let high = (150.0 + 120.0 * (i as f32 / 7.0).sin()) as usize;
        fill(60 + i * 13, 520 - high, 11, high, [0x39, 0x87, 0xE5]);
        fill(60 + i * 13, 510 - high, 11, 10, [0xF9, 0x9A, 0x2C]);
    }
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, wide as u32, tall as u32);
    e.set_color(png::ColorType::Rgb);
    e.write_header().unwrap().write_image_data(&px).unwrap();
    out
}
