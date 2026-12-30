//! Which windows share a cell. Windows of one app do: by the app's own ID when it names one, and by its program
//! otherwise. A window that matches a pin joins that pin's cell.
//!
//! The matching rules are PixelPerch's (`src/taskbar/tasks.rs` at commit 0137615, MIT, Copyright (c) 2026 Rover1218):
//! `matches_pin`, `is_web_app`, `versioned`, `is_web_helper`, `same_program`, and `window_key`. Each one is there
//! because a real app broke the simpler rule; their issue numbers are beside them. The notice is in dock/COPIED.md.

use super::list::{List, Seen};

/// An app he keeps on the dock whether it's open or not.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Pin {
    pub name: String,
    /// The app's own ID, or empty.
    pub app_id: String,
    /// Its program's whole path, or empty.
    pub exe: String,
    /// What the shell opens it by, and finds its icon by: `shell:AppsFolder\ID`, or a path.
    pub open: String,
}

/// One cell: a pinned app, or an app with windows open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub key: String,
    pub pin: Option<usize>,
    /// Oldest first.
    pub windows: Vec<Seen>,
    pub front: bool,
    pub wants: bool,
}

fn same(a: &str, b: &str) -> bool {
    !a.is_empty() && a.to_lowercase() == b.to_lowercase()
}

/// A website installed as an app from a Chromium browser. Its ID is the browser's with `_crx_` and the site's own.
pub fn is_web_app(app_id: &str) -> bool {
    app_id.contains("_crx_")
}

/// `root\app-1.2.3\name.exe` as (root, name): an app that updates itself into a folder for each version, with its
/// updater in `root`. Some name the folders after the program instead: `root\name-1.2.3\name.exe`.
fn versioned(exe: &str) -> Option<(String, String)> {
    let lower = exe.to_lowercase();
    let mut parts = lower.rsplitn(3, '\\');
    let (name, dir, root) = (parts.next()?, parts.next()?, parts.next()?);
    let own = || dir.strip_prefix(name.strip_suffix(".exe")?)?.strip_prefix('-');
    let version = dir.strip_prefix("app-").or_else(own)?;
    (version.starts_with(|c: char| c.is_ascii_digit()) && !root.is_empty()).then(|| (root.to_string(), name.to_string()))
}

/// Whether `win` is the program that draws `pin`'s windows: `NAMEwebhelper.exe` somewhere under the folder of
/// `NAME.exe` (their issue 143). The whole name counts, because other programs in that folder are apps of their own.
fn is_web_helper(pin: &str, win: &str) -> bool {
    let (pin, win) = (pin.to_lowercase(), win.to_lowercase());
    let Some((root, name)) = pin.rsplit_once('\\').and_then(|(root, file)| Some((root, file.strip_suffix(".exe")?))) else { return false };
    let inside = win.strip_prefix(root).is_some_and(|rest| rest.starts_with('\\'));
    inside && win.rsplit('\\').next().and_then(|f| f.strip_suffix("webhelper.exe")).is_some_and(|f| f == name)
}

/// Whether a pin's program is the window's program: the same file, the one that draws its windows, the same
/// self-updating app in another version's folder, or what its shortcut starts beside those folders.
fn same_program(pin: &str, win: &str) -> bool {
    if same(pin, win) || is_web_helper(pin, win) {
        return true;
    }
    let Some((root, name)) = versioned(win) else { return false };
    match versioned(pin) {
        Some((r, n)) => r == root && n == name,
        None => pin.to_lowercase().rsplit_once('\\').is_some_and(|(r, file)| (file == "update.exe" || file == name) && r == root),
    }
}

pub fn matches_pin(w: &Seen, p: &Pin) -> bool {
    match (!p.app_id.is_empty(), !w.app_id.is_empty()) {
        // Both name an app, so as on Windows that alone decides. Each of a browser's profiles names its own (their
        // issue 173).
        (true, true) => same(&p.app_id, &w.app_id),
        // A website installed as an app runs the browser's program but is an app of its own (their issue 54).
        (false, true) if is_web_app(&w.app_id) => false,
        _ => !p.exe.is_empty() && same_program(&p.exe, &w.exe),
    }
}

/// The pin a window goes under: the one with its own ID, else the first of its program.
fn pin_of(w: &Seen, pins: &[Pin]) -> Option<usize> {
    let by_id = |p: &Pin| !w.app_id.is_empty() && same(&p.app_id, &w.app_id);
    pins.iter().position(by_id).or_else(|| pins.iter().position(|p| matches_pin(w, p)))
}

/// What groups a window that matches no pin.
pub fn window_key(w: &Seen) -> String {
    if !w.app_id.is_empty() {
        w.app_id.to_lowercase()
    } else if !w.exe.is_empty() {
        w.exe.to_lowercase()
    } else {
        format!("window:{}", w.id)
    }
}

fn pin_key(i: usize, p: &Pin) -> String {
    if !p.app_id.is_empty() {
        p.app_id.to_lowercase()
    } else if !p.exe.is_empty() {
        p.exe.to_lowercase()
    } else {
        format!("pin:{i}")
    }
}

// All copies, including the old name and the versioned folders, share
// the permanent Rocker button. Leave the pins on disk for older versions.
pub fn rocker(path: &str) -> bool {
    let file = path.rsplit(['\\', '/']).next().unwrap_or_default();
    ["rocker.exe", "rocker-starter.exe", "rocker starter.exe", "desk-control.exe", "rocker-dock.exe"]
        .iter().any(|name| file.eq_ignore_ascii_case(name))
}

/// The dock's cells, left to right: the pins in their own order, then other open apps in the order they were opened.
pub fn groups(pins: &[Pin], list: &List) -> Vec<Group> {
    let mut out: Vec<Group> = pins.iter().enumerate().map(|(i, p)| Group { key: pin_key(i, p), pin: Some(i), windows: Vec::new(), front: false, wants: false }).collect();
    for w in list.windows() {
        if rocker(&w.exe) { continue; }
        let at = match pin_of(w, pins) {
            Some(pin) => pin,
            None => {
                let key = window_key(w);
                match out.iter().position(|g| g.pin.is_none() && g.key == key) {
                    Some(at) => at,
                    None => {
                        out.push(Group { key, pin: None, windows: Vec::new(), front: false, wants: false });
                        out.len() - 1
                    }
                }
            }
        };
        let g = &mut out[at];
        g.front |= list.front() == Some(w.id);
        g.wants |= list.wants(w.id);
        g.windows.push(w.clone());
    }
    // Remove pins after grouping. Until this point each pin's original
    // index must still point to the matching element in out.
    out.retain(|g| g.pin.is_none_or(|i| {
        let p = &pins[i];
        !(rocker(&p.exe) || rocker(&p.open) || rocker(&p.app_id)
          || (p.exe.is_empty() && p.name.eq_ignore_ascii_case("Rocker")))
    }));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::list::News;
    use super::super::list::tests::Made;

    fn w(id: isize, exe: &str, app_id: &str) -> Seen {
        Seen { id, title: format!("w{id}"), app_id: app_id.into(), exe: exe.into() }
    }

    fn pin(exe: &str, app_id: &str) -> Pin {
        Pin { name: "Made".into(), app_id: app_id.into(), exe: exe.into(), open: exe.into() }
    }

    #[test]
    fn rocker_copies_pins_panels_and_restarts_never_create_an_app_cell() {
        let desk = Made::default();
        let pins = [pin("Rocker Starter.exe", ""), pin("notes.exe", ""), pin("Rocker.exe", "")];
        desk.open(1, "notes.exe", "Rocker");
        let check = || {
            let list = List::read(&desk);
            let g = groups(&pins, &list);
            assert_eq!(g.len(), 1);
            assert_eq!(g[0].windows[0].exe, "notes.exe");
        };
        check();
        desk.open(2, r"c:\one\Rocker.exe", "Rocker");
        check();
        desk.open(3, r"d:\old\rocker.exe", "Rocker Search");
        desk.open(4, "desk-control.exe", "Clipboard");
        desk.open(5, "Rocker.exe", "Quick controls");
        check();
        desk.close(2);
        check();
        desk.open(6, "Rocker.exe", "Rocker");
        check();
    }

    #[test]
    fn pins_come_first_then_other_apps_in_the_order_they_opened() {
        let desk = Made::default();
        desk.open(1, "c:\\made\\paint.exe", "Paint");
        desk.open(2, "c:\\made\\notes.exe", "Notes");
        desk.open(3, "c:\\made\\paint.exe", "Paint 2");
        desk.open(4, "c:\\made\\mail.exe", "Mail");
        let mut list = List::read(&desk);
        list.hear(News::Wants(1), &desk);
        let pins = [pin("C:\\Made\\Mail.exe", ""), pin("c:\\made\\shell.exe", "")];
        let g = groups(&pins, &list);
        let shape: Vec<(Option<usize>, Vec<isize>)> = g.iter().map(|g| (g.pin, g.windows.iter().map(|w| w.id).collect())).collect();
        assert_eq!(shape, [(Some(0), vec![4]), (Some(1), vec![]), (None, vec![1, 3]), (None, vec![2])]);
        assert!(g[0].front && !g[2].front, "the mail window opened last, so it's in front");
        assert!(g[2].wants && !g[3].wants);
    }

    #[test]
    fn the_apps_own_id_decides_before_its_program_does() {
        // Two profiles of one browser: one program, two IDs, two cells.
        let pins = [pin("c:\\made\\browser.exe", "Made.Browser.Work"), pin("c:\\made\\browser.exe", "Made.Browser.Home")];
        assert_eq!(pin_of(&w(1, "c:\\made\\browser.exe", "made.browser.home"), &pins), Some(1));
        assert_eq!(pin_of(&w(2, "c:\\made\\browser.exe", "Made.Browser.Other"), &pins), None);
        assert_eq!(pin_of(&w(3, "c:\\made\\browser.exe", ""), &pins), Some(0), "a window that names none joins its program's first pin");
        assert_eq!(window_key(&w(2, "c:\\made\\browser.exe", "Made.Browser.Other")), "made.browser.other");
    }

    #[test]
    fn a_website_installed_as_an_app_gets_its_own_cell_beside_its_browser() {
        let browser = pin("c:\\made\\browser.exe", "");
        assert!(!matches_pin(&w(1, "c:\\made\\browser.exe", "Made.Browser._crx_abcdef"), &browser));
        assert!(matches_pin(&w(2, "c:\\made\\browser.exe", ""), &browser));
    }

    #[test]
    fn an_app_that_updates_into_version_folders_stays_with_its_pin() {
        // The shortcut starts the updater, or an older version's program.
        let updater = "c:\\made\\chatter\\update.exe";
        let old = "c:\\made\\chatter\\app-1.0.9\\chatter.exe";
        let now = "c:\\made\\chatter\\app-1.1.0\\chatter.exe";
        assert!(same_program(updater, now));
        assert!(same_program(old, now));
        assert!(same_program("c:\\made\\chatter\\chatter.exe", now), "a launcher with the program's own name");
        assert!(same_program("c:\\made\\talk\\talk-24.1\\talk.exe", "c:\\made\\talk\\talk-24.2\\talk.exe"), "folders named after the program");
        assert!(!same_program("c:\\made\\other\\update.exe", now));
        assert!(!same_program("c:\\made\\chatter\\other.exe", now));
        assert!(!same_program(updater, "c:\\made\\chatter\\tools\\chatter.exe"), "not a version folder");
    }

    #[test]
    fn a_helper_that_draws_an_apps_windows_joins_it_and_the_apps_beside_it_dont() {
        let pin = "C:\\Made\\Games\\games.exe";
        assert!(same_program(pin, "c:\\made\\games\\bin\\web\\gameswebhelper.exe"));
        assert!(!same_program(pin, "c:\\made\\games\\library\\quest\\quest.exe"), "a game in its folder is its own app");
        assert!(!same_program(pin, "c:\\made\\games\\bin\\otherwebhelper.exe"));
        assert!(!same_program(pin, "c:\\made\\games2\\bin\\gameswebhelper.exe"), "a folder that only starts alike");
    }

    #[test]
    fn a_window_with_nothing_to_go_by_stands_alone() {
        assert_eq!(window_key(&w(7, "", "")), "window:7");
        assert_eq!(pin_of(&w(7, "", ""), &[pin("", ""), pin("c:\\made\\a.exe", "")]), None);
    }
}
