//! Runs the clipboard history on its own, for pictures, checks, and measuring. Desk Control doesn't use this. It never
//! touches his clipboard: it either has a stand-in for it, or a clipboard of its own.
//!
//!     try-clipboard check                   is everything it leans on still there? Changes nothing. Exits 1 if not
//!     try-clipboard shots FOLDER [state ...]   every state at every size, off screen, with made-up things
//!     try-clipboard walk                    the real window on a hidden desktop, with made-up things. Exits 1 if anything's wrong
//!     try-clipboard speed [300]             the same with 5,000 or 300 things, for time and memory
//!     try-clipboard live                    100 copies in a second and a 50 MB picture, on a clipboard of its own

mod live;
mod made;
mod off;
mod real;
mod shots;

use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    rocker_theme::Chosen::set_for_try();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("shots") if args.len() > 1 => shots::all(Path::new(&args[1]), &args[2..]),
        Some("walk" | "speed" | "few") => return ExitCode::from(real::hidden(&args)),
        Some("inside") => return ExitCode::from(real::inside(&args[1..])),
        Some("live") => return ExitCode::from(live::all()),
        Some("check") => {
            let lines = desk_clipboard::check::all();
            for (name, result) in &lines {
                match result {
                    Ok(said) => println!("ok      {name}: {said}"),
                    Err(e) => println!("BROKEN  {name}: {e}"),
                }
            }
            return ExitCode::from(lines.iter().any(|l| l.1.is_err()) as u8);
        }
        _ => {
            eprintln!("try-clipboard check | shots FOLDER [state ...] | walk | speed | live");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
