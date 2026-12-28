//! From the window rules to what the dock shows: each cell's name and face, and how long to wait for quiet. Plain
//! facts in and out, so tests need no Windows.

use crate::group::{Group, Pin};
use crate::list::{News, Seen};
use crate::look::Mark;
use crate::model::{App, Face, Win};
use crate::pins::{APPS, EXPLORER_ID};

/// How long nothing must have been said before the dock works things out again: Windows sends its news in floods
/// while a window is dragged.
pub const QUIET_MS: u64 = 50;
/// The longest a flood can hold the dock back.
pub const AT_MOST_MS: u64 = 200;

/// News that has been heard and not yet acted on.
#[derive(Default, Debug)]
pub struct Waiting {
    news: Vec<News>,
    /// When the first of them came, in milliseconds on any clock that only goes forward.
    since: Option<u64>,
}

impl Waiting {
    /// Keep one piece of news. Returns how long to wait from `now` before acting, which is never past `AT_MOST_MS`
    /// from the first piece.
    pub fn add(&mut self, news: News, now: u64) -> u32 {
        // The same thing said twice in a row is one thing.
        if self.news.last() != Some(&news) {
            self.news.push(news);
        }
        let since = *self.since.get_or_insert(now);
        let left = (since + AT_MOST_MS).saturating_sub(now);
        left.clamp(1, QUIET_MS) as u32
    }

    // While a game is in front we don't need to process each title
    // change. Remember the latest request to refresh each window once.
    pub fn defer(&mut self, news: News) {
        if !self.news.contains(&news) { self.news.push(news); }
    }

    pub fn take(&mut self) -> Vec<News> {
        self.since = None;
        std::mem::take(&mut self.news)
    }

    pub fn is_empty(&self) -> bool {
        self.news.is_empty()
    }
}

/// The apps whose icons are ours: File Explorer, Settings, Terminal, and the Recycle Bin, as design/windows-look/
/// NOTES.md lists them. Every other app keeps its own icon, untouched.
pub fn ours(app_id: &str, exe: &str, open: &str) -> Option<Mark> {
    let (id, exe, open) = (app_id.to_lowercase(), exe.to_lowercase(), open.to_lowercase());
    if id == EXPLORER_ID.to_lowercase() || exe.ends_with("\\explorer.exe") {
        Some(Mark::FileExplorer)
    } else if id.starts_with("windows.immersivecontrolpanel") {
        Some(Mark::Settings)
    } else if id.starts_with("microsoft.windowsterminal") || exe.ends_with("\\windowsterminal.exe") {
        Some(Mark::Terminal)
    } else if open.contains("645ff040-5081-101b-9f08-00aa002f954e") {
        Some(Mark::RecycleBin)
    } else {
        None
    }
}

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

/// The dock's apps from its cells. `name` and `face` are asked once for each cell, and may look things up.
pub fn apps(pins: &[Pin], groups: &[Group], mut name: impl FnMut(&Group, Option<&Pin>) -> String, mut face: impl FnMut(&Group, Option<&Pin>) -> Face) -> Vec<App> {
    groups
        .iter()
        .map(|g| {
            let pin = g.pin.and_then(|i| pins.get(i));
            App {
                key: g.key.clone(),
                name: name(g, pin),
                face: face(g, pin),
                pinned: pin.is_some(),
                windows: g.windows.iter().map(|w| Win { id: w.id, title: w.title.clone() }).collect(),
                front: g.front,
                wants: g.wants,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::group::groups;
    use crate::list::List;
    use crate::list::tests::Made;

    #[test]
    fn a_flood_is_waited_out_but_never_for_long() {
        let mut w = Waiting::default();
        assert_eq!(w.add(News::Sized, 1000), 50, "the first piece waits for 50 ms of quiet");
        assert_eq!(w.add(News::Made(1), 1040), 50, "more news starts the quiet again");
        assert_eq!(w.add(News::Made(2), 1170), 30, "but nothing is held past 200 ms from the first");
        assert_eq!(w.add(News::Made(3), 1260), 1, "and past that it's acted on at once");
        assert_eq!(w.take().len(), 4);
        assert!(w.is_empty());
        assert_eq!(w.add(News::Sized, 5000), 50, "the next flood starts from its own first piece");
    }

    #[test]
    fn the_same_news_twice_in_a_row_is_kept_once() {
        let mut w = Waiting::default();
        for _ in 0..40 {
            w.add(News::Sized, 0);
        }
        w.add(News::Changed(7), 0);
        w.add(News::Sized, 0);
        assert_eq!(w.take(), vec![News::Sized, News::Changed(7), News::Sized]);
    }

    #[test]
    fn only_four_apps_wear_our_icons() {
        assert_eq!(ours("Microsoft.Windows.Explorer", "", ""), Some(Mark::FileExplorer));
        assert_eq!(ours("", "c:\\windows\\explorer.exe", ""), Some(Mark::FileExplorer));
        assert_eq!(ours("windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel", "", ""), Some(Mark::Settings));
        assert_eq!(ours("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App", "", ""), Some(Mark::Terminal));
        assert_eq!(ours("", "", "::{645FF040-5081-101B-9F08-00AA002F954E}"), Some(Mark::RecycleBin));
        assert_eq!(ours("Made.Browser", "c:\\made\\browser.exe", "c:\\made\\browser.lnk"), None, "every other app keeps its own icon");
        assert_eq!(ours("", "c:\\made\\myexplorer.exe", ""), None);
    }

    #[test]
    fn an_icon_is_asked_for_by_the_app_first_and_its_shortcut_last() {
        let pin = Pin { name: "Made".into(), app_id: "Made.App".into(), exe: "c:\\made\\app.exe".into(), open: "c:\\made\\app.lnk".into() };
        let seen = Seen { id: 1, title: String::new(), app_id: "Made.App".into(), exe: "c:\\made\\app.exe".into() };
        assert_eq!(icon_names(Some(&pin), Some(&seen)), ["shell:AppsFolder\\Made.App", "c:\\made\\app.exe", "c:\\made\\app.lnk"]);
        let bare = Seen { id: 2, title: String::new(), app_id: String::new(), exe: "c:\\made\\tool.exe".into() };
        assert_eq!(icon_names(None, Some(&bare)), ["c:\\made\\tool.exe"], "no app ID means no made-up shell name");
        assert!(icon_names(None, None).is_empty());
    }

    #[test]
    fn a_program_with_no_name_is_called_by_its_file() {
        assert_eq!(name_from_path("c:\\tools\\paint shop.exe"), "Paint shop");
        assert_eq!(name_from_path("notes"), "Notes");
        assert_eq!(name_from_path(""), "");
    }

    #[test]
    fn cells_become_apps_with_their_windows_in_order() {
        let desk = Made::default();
        desk.open(1, "c:\\made\\notes.exe", "First");
        desk.open(2, "c:\\made\\notes.exe", "Second");
        desk.open(3, "c:\\made\\sums.exe", "Sums");
        let mut list = List::read(&desk);
        list.hear(News::Front(Some(2)), &desk);
        let pins = [Pin { name: "Notes".into(), app_id: String::new(), exe: "c:\\made\\notes.exe".into(), open: "c:\\made\\notes.lnk".into() }, Pin { name: "Never open".into(), app_id: String::new(), exe: "c:\\made\\never.exe".into(), open: "c:\\made\\never.exe".into() }];
        let all = apps(&pins, &groups(&pins, &list), |g, pin| pin.map_or_else(|| name_from_path(&g.windows[0].exe), |p| p.name.clone()), |_, _| Face::Blank);
        let said: Vec<_> = all.iter().map(|a| (a.name.as_str(), a.pinned, a.windows.len(), a.front)).collect();
        assert_eq!(said, [("Notes", true, 2, true), ("Never open", true, 0, false), ("Sums", false, 1, false)]);
        assert_eq!(all[0].windows[1], Win { id: 2, title: "Second".into() });
    }
}
