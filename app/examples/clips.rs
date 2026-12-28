//! For tests\try_install.ps1: a clipboard history is made in one folder, the installer moves it, and it has to open from
//! the new one. This is the store the program itself keeps, locked with his Windows sign-in, and nothing here goes near
//! the real clipboard or his real history.
//!
//!     clips add FOLDER TEXT     keep TEXT in the history in FOLDER
//!     clips list FOLDER         print the text of everything in it, one on each line
use std::path::Path;
use std::process::ExitCode;

use desk_clipboard::store::{Head, Kind, Store};

/// A time of its own, so nothing here is ever old enough to be cleared out.
const NOW: u64 = 1_800_000_000;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let done = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["add", folder, text] => Store::open(Path::new(folder), NOW).and_then(|mut store| {
            let size = [text.chars().count() as u32, 0];
            let head = Head { kind: Kind::Text, first: NOW, mark: NOW, from: "try_install".into(), text: text.into(), size, cut: false, folder: false };
            store.add(head, Vec::new(), NOW)?;
            store.settle()
        }),
        ["list", folder] => Store::open(Path::new(folder), NOW).and_then(|mut store| {
            for (_, _, head) in store.read()? {
                println!("{}", head.text);
            }
            Ok(())
        }),
        _ => {
            eprintln!("clips add FOLDER TEXT, or clips list FOLDER");
            return ExitCode::from(2);
        }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("FAILED: {e}");
            ExitCode::FAILURE
        }
    }
}
