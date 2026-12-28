//! Every state at every size, as pictures.

use std::path::Path;

use desk_clipboard::picture::Picture;
use desk_clipboard::window::Ui;
use slint::platform::Key;

use crate::made::{World, screen};
use crate::off::{self, Shown};

const STATES: [&str; 23] = [
    "open", "find", "picture", "colour", "link", "folder", "settings", "clear", "wipe", "none", "none-long", "off", "off-kept", "empty", "text", "long",
    "rtl", "emoji", "tall", "tiny", "many", "trouble", "full",
];
const SIZES: [[i32; 2]; 3] = [[1240, 640], [1920, 1080], [2560, 1440]];
const SCALES: [f32; 3] = [1.0, 1.5, 2.0];

const HEBREW: &str = "שלום, נתראה ביום שלישי בשעה 10:30 ליד הנמל, ואל תשכחו להביא את המפה.";
const ARABIC: &str = "مرحبا، موعدنا يوم الثلاثاء الساعة 10:30 بجانب الميناء.";
const EMOJI: &str = "Birthday 🎂 on Saturday 🌤️, bring 🧃 and 👩‍👩‍👧 come at 3 🎉";

fn world(state: &str) -> World {
    match state {
        "off" => World::new("on=0\nkeep=7"),
        "off-kept" => World::mockup("on=0\nkeep=7"),
        "empty" => World::new("on=1\nkeep=7"),
        "many" => World::many(),
        "long" | "rtl" | "emoji" | "tall" | "tiny" => {
            let w = World::mockup("on=1\nkeep=7");
            let long = "Minutes of the spring planning meeting, with every note, correction, photograph, and seating chart from all four of the working groups, the way they were read out. ".repeat(60);
            w.text(&long, "A program with quite a long name for one", 50);
            w.text(&"unbroken".repeat(200), "Visual Studio Code", 45);
            w.text(HEBREW, "Firefox", 40);
            w.text(ARABIC, "Firefox", 35);
            w.text(EMOJI, "Discord", 30);
            w.picture(&screen(300, 4000), "ShareX", 25);
            w.picture(&Picture { wide: 16, tall: 16, dots: [[0xFF, 0x9A, 0x2E, 255], [0x4F, 0x9D, 0xC4, 255]].concat().repeat(128) }, "Paint", 20);
            w.files(&[r"C:\Users\Public\Documents\Minutes of the spring planning meeting with every note and every correction, final version 12 (copy).txt", r"C:\Users\Public\Documents\two.txt"], false, "File Explorer", 15);
            w
        }
        _ => World::mockup("on=1\nkeep=7"),
    }
}

fn set(state: &str, s: &Shown) {
    // Down to the first one with this in its name.
    let pick = |name: &str| s.ui(|ui: &mut Ui| {
        for _ in 0..30 {
            if ui.current().is_some_and(|c| c.name().contains(name)) {
                return;
            }
            ui.step(1, false);
        }
        panic!("{name} isn't there");
    });
    match state {
        "find" => s.typing("cargo"),
        "none" => s.typing("invoice"),
        "none-long" => s.typing("a very long question that nothing he has ever copied on this computer could possibly say, whatever it was, ever"),
        "picture" => pick("Picture"),
        "colour" => pick("#FF9A2E"),
        "link" => pick("slint.dev"),
        "folder" => pick("Public"),
        "text" => pick("The panel opens"),
        "settings" => s.settings(),
        "clear" => {
            s.settings();
            (0..6).for_each(|_| s.key(Key::Tab));
            s.key(Key::Return);
        }
        "wipe" => {
            s.settings();
            (0..7).for_each(|_| s.key(Key::Tab));
            s.key(Key::Return);
        }
        "long" => pick("Minutes of the spring planning meeting, with"),
        "rtl" => pick("שלום"),
        "emoji" => pick("Birthday"),
        "tall" => pick("300 by 4000"),
        "tiny" => pick("16 by 16"),
        "many" => s.ui(|ui| ui.step(3, true)),
        "trouble" => s.ui(|ui| ui.say("Windows won’t let Rocker paste into an app running as administrator. Your copy is on the clipboard. Press Ctrl+V there.".into())),
        "full" => s.ui(|ui| ui.win.set_foot("The disk is full, so 3 copies are only in memory until there's room.".into())),
        _ => {}
    }
}

pub fn all(to: &Path, only: &[String]) {
    std::fs::create_dir_all(to).unwrap();
    off::begin();
    let mut n = 0;
    for state in STATES.iter().filter(|s| only.is_empty() || only.iter().any(|o| o == *s)) {
        let w = world(state);
        for size in SIZES {
            for scale in SCALES {
                let s = off::open(&w.core, off::screen(size, scale));
                set(state, &s);
                off::save(&to.join(format!("{state}-{}-{}.png", size[0], (scale * 100.0) as u32)), s.on_screen());
                desk_clipboard::window::close();
                n += 1;
            }
        }
    }
    println!("{n} pictures in {}", to.display());
}
