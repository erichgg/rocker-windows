//! What to call an app nothing names, and what to ask the shell for its icon. The app's Quick page shares this file with
//! the dock (`app/src/open_apps.rs`), so it names the files beside it with `super`.

use super::group::Pin;
use super::list::Seen;
use super::pins::APPS;

/// What to ask the shell for a cell's icon, the best first: the app by its ID, its program, then what the pin opens.
/// A shortcut comes last because the shell may draw its little arrow on the icon.
pub fn icon_names(pin: Option<&Pin>, first: Option<&Seen>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |name: String| {
        if !name.is_empty() && !name.ends_with('\\') && !out.contains(&name) {
            out.push(name);
        }
    };
    if let Some(p) = pin {
        add(format!("{APPS}{}", p.app_id));
        add(p.exe.clone());
        add(p.open.clone());
    }
    if let Some(w) = first {
        add(format!("{APPS}{}", w.app_id));
        add(w.exe.clone());
    }
    out
}

/// A name from a program's path when nothing better is known: `c:\tools\paint shop.exe` gives "Paint shop".
pub fn name_from_path(exe: &str) -> String {
    let file = exe.rsplit('\\').next().unwrap_or(exe);
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let mut letters = stem.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => String::new(),
    }
}
