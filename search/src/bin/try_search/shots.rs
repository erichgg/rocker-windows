//! Every state at every size, as pictures.

use std::path::{Path, PathBuf};

use desk_search::Search;

use crate::made::{LONG, World};
use crate::off::{self, Shown};

pub const STATES: [&str; 22] = [
    "empty", "typing", "file", "page", "folder", "sum", "unit", "none", "reading", "own", "look", "long", "rtl", "emoji", "one", "many", "deep",
    "trouble", "slow", "typo", "none-long", "whole",
];
pub const SIZES: [[i32; 2]; 3] = [[1240, 640], [1920, 1080], [2560, 1440]];
pub const SCALES: [f32; 3] = [1.0, 1.5, 2.0];

pub fn set(state: &str, s: &Shown) {
    s.typing(match state {
        "typing" => "de",
        "file" => "compare",
        "page" => "compare.html",
        "folder" => "harbor",
        "sum" => "12.5% of 840",
        "unit" => "180 lb in kg",
        "none" => "quasar",
        "reading" => "compare",
        "own" => "memory",
        "look" => "evening",
        "long" | "whole" => "minutes spring",
        "rtl" => "2026",
        "emoji" => "birthday",
        "one" => "boiler",
        "many" | "deep" => "e",
        "trouble" | "slow" => "packing",
        "typo" => "discrod",
        "none-long" => "a very long question that nothing on this whole computer could possibly be called by anybody at all, ever",
        _ => "",
    });
    let pick = |name: &str| s.ui(|ui| {
        for _ in 0..12 {
            if ui.current().is_some_and(|c| c.name.ends_with(name)) {
                break;
            }
            ui.step(1, false);
        }
    });
    match state {
        "file" => pick(".png"),
        "folder" => pick("harbor-map"),
        "rtl" => pick(".txt"),
        "reading" => s.ui(|ui| ui.win.set_reading(true)),
        "whole" => s.point_at_name(),
        "deep" => s.ui(|ui| ui.step(26, false)),
        "trouble" => s.ui(|ui| ui.say("packing list.txt isn't there any more, so it's off the list.".into())),
        "slow" => s.ui(|ui| ui.say_slow("Still opening packing list.txt.".into())),
        _ => {}
    }
}

/// What Space can be pressed on.
fn peeks(world: &World) -> Vec<(&'static str, PathBuf)> {
    let at = |path: &str| world.home.join(path);
    let long = world.put(&format!(r"Household\Travel\{LONG}"), "Minutes\n\nEverybody was there.\n");
    world.put(r"Household\Travel\boarding.dat", &"\0".repeat(48_213));
    std::fs::create_dir_all(at("empty folder")).unwrap();
    vec![
        ("space-picture", at(r"Workshop\harbor-map\design\tides\compare.png")),
        ("space-text", at(r"Workshop\harbor-map\app\src\main.rs")),
        ("space-folder", at(r"Workshop\harbor-map")),
        ("space-none", at(r"Household\Travel\boarding.dat")),
        ("space-long", long),
        ("space-blank", at(r"Downloads\notes.txt")),
        ("space-empty-folder", at("empty folder")),
        ("space-gone", at("not here.txt")),
    ]
}

pub fn all(to: &Path, only: &[String]) {
    std::fs::create_dir_all(to).unwrap();
    off::begin();
    let _com = desk_search::apps::Com::new();
    let world = World::new().with_t3(&["harbor-map", "paper-lantern", "recipe-box"]);
    let search: Search = world.search();
    // SAFETY: nothing else here reads it while it changes. The Space preview says where a file is from here on.
    unsafe { std::env::set_var("USERPROFILE", &world.home) };
    let mut n = 0;
    for state in STATES.iter().filter(|s| only.is_empty() || only.iter().any(|o| o == *s)) {
        for size in SIZES {
            for scale in SCALES {
                let s = off::open(&search, off::screen(size, scale));
                set(state, &s);
                off::save(&to.join(format!("{state}-{}-{}.png", size[0], (scale * 100.0) as u32)), s.on_screen());
                desk_search::window::close();
                n += 1;
            }
        }
    }
    for (state, file) in peeks(&world).iter().filter(|(s, _)| only.is_empty() || only.iter().any(|o| o == s || o == "space")) {
        for size in SIZES {
            for scale in SCALES {
                let (s, _win) = off::peek(file, off::screen(size, scale));
                off::save(&to.join(format!("{state}-{}-{}.png", size[0], (scale * 100.0) as u32)), s.on_screen());
                n += 1;
            }
        }
    }
    println!("{n} pictures in {}", to.display());
}
