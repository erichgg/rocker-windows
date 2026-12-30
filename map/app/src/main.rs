//! Rocker Map, Library, Roadmap, and Calendar. `pc-map` opens the window. `pc-map picture FILE.png` draws it without one.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod app;
mod day;
mod early;
mod find;
mod folders;
mod gpu;
mod hand;
mod library;
mod laptop;
mod project_links;
mod load;
mod look;
mod open;
mod pc;
mod peek;
mod pictures;
mod press;
mod quiet;
mod regrow;
mod roadmap;
mod ready;
mod save;
mod scene;
mod depth;
mod excerpt;
mod sidebar;
mod schedule;
mod steer;
mod templum;
mod text;
mod thumbs;
mod tree;
mod views;
mod window;

use slint::wgpu_30::wgpu;
use templum::*;

pub const NAME: &str = include_str!("../name.txt");

slint::include_modules!();

fn main() {
    std::panic::set_hook(Box::new(|p| {
        if !window::repeated_failure() { save::note(&format!("stopped: {p}")) }
    }));
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.first().map(String::as_str) {
        Some("picture") => quiet::run(&a[1..]),
        Some("--picture") => early::make(a.get(1).map_or("Window", String::as_str)),
        _ => window::run(),
    }
}
