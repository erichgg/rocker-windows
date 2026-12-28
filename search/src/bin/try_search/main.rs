//! Runs the search on its own, for pictures, checks, and measuring. Desk Control doesn't use this.
//!
//!     try-search shots FOLDER [state ...]   every state at every size, off screen, with made-up files
//!     try-search walk                       the real window on a hidden desktop, with made-up files. Exits 1 if anything's wrong
//!     try-search space [pause]              Space on a file, with Windows' own list of files on a hidden desktop. `pause` measures
//!                                           how long Explorer remembers the start of a name
//!     try-search speed DATA-FOLDER          the same with his real folders, read-only, for time and memory. Only prints numbers
//!     try-search mem DATA-FOLDER            where the memory goes, step by step
//!     try-search found DATA-FOLDER LIST     how many of the paths in LIST are found. Only prints numbers
//!     try-search top DATA-FOLDER LIST       where what he'd want comes, for each thing he'd type
//!     try-search check DATA-FOLDER          does it still work? No window, changes nothing, and exits 1 if not, or 75 if the PC is too busy to say

mod made;
mod off;
mod real;
mod shots;
mod space;

use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    rocker_theme::Chosen::set_for_try();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("shots") if args.len() > 1 => shots::all(Path::new(&args[1]), &args[2..]),
        Some("walk" | "mem" | "space" | "speed" | "first" | "idle") => return ExitCode::from(real::hidden(&args)),
        Some("inside") => return ExitCode::from(real::inside(&args[1..])),
        Some("found") if args.len() > 2 => real::found(Path::new(&args[1]), Path::new(&args[2])),
        Some("top") if args.len() > 2 => real::top(Path::new(&args[1]), Path::new(&args[2])),
        Some("check") if args.len() > 1 => {
            let verdict = desk_search::check::run(&desk_search::Config::standard(Path::new(&args[1])), |l| println!("{l}"));
            return ExitCode::from(verdict.code());
        }
        _ => {
            eprintln!("try-search shots FOLDER [state ...] | walk | idle | first DATA-FOLDER | speed DATA-FOLDER | found DATA-FOLDER LIST | top DATA-FOLDER LIST | check DATA-FOLDER");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
