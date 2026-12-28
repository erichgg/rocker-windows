//! Made-up things to have copied, and a stand-in for pasting, so nothing real is read, changed, or typed into.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use desk_clipboard::keep::{DAY, Keeper};
use desk_clipboard::picture::{self, Picture};
use desk_clipboard::store::{HEAD, Head, Kind, Part, Side};
use desk_clipboard::win::{self, Back};
use desk_clipboard::{Core, Doer, Host};

#[derive(Default)]
pub struct Log(pub Mutex<Vec<String>>);
impl Host for Log {
    fn log(&self, line: &str) {
        self.0.lock().unwrap().push(line.into());
    }
}

/// Writes down what would have been pasted.
#[derive(Default)]
pub struct Quiet {
    pub put: Mutex<Vec<Back>>,
    pub pasted: Mutex<u32>,
    /// What to say went wrong, when something should.
    pub fails: Mutex<Option<String>>,
}
impl Doer for Quiet {
    fn put(&self, back: Back) -> Result<(), String> {
        self.put.lock().unwrap().push(back);
        Ok(())
    }
    fn paste(&self, _: isize) -> Result<(), String> {
        if let Some(e) = self.fails.lock().unwrap().clone() {
            return Err(e);
        }
        *self.pasted.lock().unwrap() += 1;
        Ok(())
    }
    fn turn(&self, _: bool) {}
}

pub struct World {
    pub folder: PathBuf,
    pub host: Arc<Log>,
    pub doer: Arc<Quiet>,
    pub core: Arc<Core>,
}

const MINUTE: u64 = 60;
const HOUR: u64 = 3600;

impl World {
    pub fn new(settings: &str) -> World {
        static N: AtomicU32 = AtomicU32::new(0);
        let folder = std::env::temp_dir().join(format!("desk-clipboard-{}-{}", std::process::id(), N.fetch_add(1, Relaxed)));
        fs::create_dir_all(&folder).unwrap();
        let day = win::today(win::now());
        fs::write(folder.join("settings.txt"), format!("{settings}\nday={day}\nskipped=2\n")).unwrap();
        let (host, doer) = (Arc::new(Log::default()), Arc::new(Quiet::default()));
        let keeper = Keeper::start(&folder, win::now, host.clone());
        keeper.finish();
        World { folder, host: host.clone(), doer: doer.clone(), core: Arc::new(Core { keeper, host, doer }) }
    }

    /// `ago` in seconds. The kind comes from what it is, the way it does for a real copy.
    pub fn text(&self, text: &str, from: &str, ago: u64) -> u64 {
        let cut = text.len() > HEAD;
        let side = if cut { vec![(Part::Text, text.as_bytes().to_vec())] } else { vec![] };
        let shown = &text[..text.floor_char_boundary(HEAD)];
        self.add(Head { cut, size: [text.chars().count() as u32, 0], ..head(Kind::Text, shown, from) }, side, ago)
    }

    pub fn files(&self, files: &[&str], folder: bool, from: &str, ago: u64) -> u64 {
        self.add(Head { folder, size: [files.len() as u32, 0], ..head(Kind::Files, &files.join("\n"), from) }, vec![], ago)
    }

    pub fn picture(&self, p: &Picture, from: &str, ago: u64) -> u64 {
        let small = picture::to_png(&picture::small(p)).unwrap();
        let side = vec![(Part::Small, small), (Part::Picture, picture::to_png(p).unwrap())];
        self.add(Head { size: [p.wide, p.tall], ..head(Kind::Picture, "", from) }, side, ago)
    }

    fn add(&self, head: Head, side: Side, ago: u64) -> u64 {
        self.core.keeper.with(|s| s.add(head, side, win::now() - ago)).unwrap()
    }

    pub fn pin(&self, id: u64) {
        self.core.keeper.with(|s| s.pin(id, true, win::now())).unwrap();
    }

    /// The approved mockup's own list.
    pub fn mockup(settings: &str) -> World {
        let w = World::new(settings);
        w.text("https://slint.dev/docs", "Firefox", 2 * MINUTE);
        w.text("The panel opens in under 50 ms on the second try.\nThe first try is slower, because Windows loads the font.", "T3 Code", 9 * MINUTE);
        w.picture(&screen(1240, 640), "ShareX", 26 * MINUTE);
        w.text("#FF9A2E", "Firefox", HOUR + 60);
        w.pin(w.text("cargo build --release", "Terminal", 3 * HOUR));
        w.pin(w.text("Kitchen shelf: 82 cm wide, 24 cm deep, 3 brackets", "Obsidian", DAY));
        w.files(&[r"C:\Users\Public\Pictures"], true, "File Explorer", DAY + 60);
        w.text("Thanks, Tuesday works for me.", "Firefox", 3 * DAY);
        w
    }

    /// 5,000 things, as varied as a month of copying.
    pub fn many() -> World {
        Self::sample(5000)
    }

    pub fn sample(count: usize) -> World {
        let w = World::new("on=1\nkeep=30");
        let pick = |n: usize, from: &[&'static str]| from[n % from.len()];
        let a = ["harbor", "kitchen", "paper", "lantern", "recipe", "garden", "train", "window", "report", "summer", "bicycle", "atlas", "copper", "violin", "marble"];
        let b = ["map", "shelf", "notes", "ticket", "build", "plan", "photo", "invoice", "draft", "list", "sketch", "table", "letter"];
        let apps = ["Firefox", "Terminal", "Visual Studio Code", "Obsidian", "T3 Code", "File Explorer", "Discord"];
        for n in 0..count {
            let (x, y, z) = (pick(n * 7 + n / 15, &a), pick(n * 5 + n / 13, &b), pick(n * 11 + 3, &a));
            let (from, ago) = (pick(n * 3 + n / 7, &apps), (n as u64 * 29 * DAY) / count as u64);
            match n % 50 {
                0 | 1 => w.text(&format!("https://example.com/{x}/{y}-{n}?from={z}"), from, ago),
                2 => w.text(&format!("#{:06X}", n * 3331 % 0xFFFFFF), from, ago),
                3 | 4 => w.files(&[&format!(r"C:\Users\Public\Documents\{x}\{y} {n}.txt")], false, "File Explorer", ago),
                // A page or two, and a long log.
                5..=9 => w.text(&format!("{x} {y} {n}\n{}", format!("The {z} {y} is beside the {x}, and there are {n} of them.\n").repeat(40)), from, ago),
                10 if n % 100 == 10 => w.text(&format!("{x} log {n}\n{}", format!("2026-12-26 10:{:02} {x} {y} finished in {n} ms\n", n % 60).repeat(500)), from, ago),
                11 if n % 250 == 11 => w.picture(&screen(1920, 1080), "ShareX", ago),
                _ => w.text(&format!("The {x} {y} for the {z}, number {n}"), from, ago),
            };
        }
        w.core.keeper.with(|s| s.settle()).unwrap();
        w
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = self.core.keeper.wipe();
        self.core.keeper.stop();
        let _ = fs::remove_dir_all(&self.folder);
    }
}

fn head(kind: Kind, text: &str, from: &str) -> Head {
    static N: AtomicU32 = AtomicU32::new(1);
    Head { kind, first: win::now(), mark: N.fetch_add(1, Relaxed) as u64, from: from.into(), text: text.into(), size: [0; 2], cut: false, folder: false }
}

/// A picture of a small window with a chart in it, which looks like something he'd copy.
pub fn screen(wide: u32, tall: u32) -> Picture {
    let mut p = Picture { wide, tall, dots: Vec::with_capacity((wide * tall * 4) as usize) };
    let (w, h) = (wide as f32, tall as f32);
    for y in 0..tall {
        for x in 0..wide {
            let (fx, fy) = (x as f32 / w, y as f32 / h);
            let bar = ((fx - 0.1) / 0.8 * 9.0).floor();
            let high = 0.25 + 0.5 * (bar * 1.7).sin().abs();
            let inside = ((fx - 0.1) / 0.8 * 9.0).fract() < 0.72 && (0.1..0.9).contains(&fx);
            p.dots.extend(match () {
                _ if fy < 0.09 => [0x2B, 0x2D, 0x33, 255],
                _ if inside && fy < 0.9 && fy > 0.9 - high * 0.8 => if bar == 5.0 { [0xFF, 0x9A, 0x2E, 255] } else { [0x4F, 0x9D, 0xC4, 255] },
                _ if (fy * 10.0).fract() < 0.012 => [0xDD, 0xE1, 0xE6, 255],
                _ => [0xF6, 0xF7, 0xF9, 255],
            });
        }
    }
    p
}
