//! Finding things among what was copied, and what each one is called.

use std::path::Path;

use crate::store::{Head, Kind, State};
use crate::win;

pub struct Item {
    pub id: u64,
    pub state: State,
    pub head: Head,
    /// What a search looks in: the text and where it came from, in small letters.
    low: String,
}

/// What a row and the space beside it show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Text,
    Link,
    Colour([u8; 4]),
    File,
    Folder,
    Picture,
}

impl Item {
    pub fn new((id, state, head): (u64, State, Head)) -> Item {
        let name = if head.kind == Kind::Picture { name(&head) } else { String::new() };
        let low = format!("{}\n{}\n{}", head.text, name, head.from).to_lowercase();
        Item { id, state, head, low }
    }

    pub fn look(&self) -> Look {
        let text = self.head.text.trim();
        match self.head.kind {
            Kind::Picture => Look::Picture,
            Kind::Files if self.head.folder => Look::Folder,
            Kind::Files => Look::File,
            Kind::Text if is_link(text) => Look::Link,
            Kind::Text => colour(text).map_or(Look::Text, Look::Colour),
        }
    }

    pub fn name(&self) -> String {
        name(&self.head)
    }
}

/// Newest first, with the pinned ones on top.
pub fn sort(items: &mut [Item]) {
    items.sort_by(|a, b| b.state.pinned.cmp(&a.state.pinned).then(b.state.when.cmp(&a.state.when)).then(b.id.cmp(&a.id)));
}

/// Every word he typed is somewhere in it. The newest is first, pinned or not, because he asked for this one.
pub fn find(items: &[Item], typed: &str) -> Vec<usize> {
    let low = typed.to_lowercase();
    let words: Vec<&str> = low.split_whitespace().collect();
    if words.is_empty() {
        return (0..items.len()).collect();
    }
    let mut found: Vec<usize> = (0..items.len()).filter(|i| words.iter().all(|w| items[*i].low.contains(w))).collect();
    found.sort_by(|a, b| items[*b].state.when.cmp(&items[*a].state.when).then(items[*b].id.cmp(&items[*a].id)));
    found
}

/// The first line that says something, on one line.
fn name(head: &Head) -> String {
    match head.kind {
        Kind::Picture => format!("Picture, {} by {}", head.size[0], head.size[1]),
        Kind::Files if head.size[0] > 1 => {
            let first = head.text.lines().next().unwrap_or_default();
            let short = Path::new(first).file_name().map_or(first.into(), |n| n.to_string_lossy());
            format!("{} and {} more", plain(&short), head.size[0] - 1)
        }
        _ => plain(head.text.lines().find(|l| !l.trim().is_empty()).unwrap_or_default()),
    }
}

/// Up to 300 letters with nothing in them that would move or hide the rest.
fn plain(line: &str) -> String {
    let mut out = String::new();
    for word in line.split(|c: char| c.is_whitespace() || c.is_control() || turns(c)).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
        if out.len() > 1200 {
            break;
        }
    }
    out.chars().take(300).collect()
}

/// Marks that turn text around. A file name can use one to look like another kind of file.
fn turns(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// The font draws two dashes as one long one, which isn't what's pasted. This keeps them apart, and can't be seen.
pub fn dashes(text: &str) -> String {
    text.replace("--", "-\u{200C}-").replace("--", "-\u{200C}-")
}

/// The text shown beside the list.
pub fn shown(text: &str, most: usize) -> String {
    let text = text.trim_matches(['\n', '\r']);
    text.chars().filter(|c| !turns(*c) && (*c == '\n' || !c.is_control() || *c == '\t')).map(|c| if c == '\t' { ' ' } else { c }).take(most).collect()
}

fn is_link(text: &str) -> bool {
    (text.starts_with("https://") || text.starts_with("http://")) && !text.contains(char::is_whitespace)
}

/// "#FF9A2E", "#f92", "#FF9A2E80", and "rgb(255, 154, 46)"
pub fn colour(text: &str) -> Option<[u8; 4]> {
    if let Some(hex) = text.strip_prefix('#') {
        if hex.len() > 8 {
            return None;
        }
        let d: Vec<u8> = hex.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect::<Option<_>>()?;
        let two = |i: usize| d[i] * 16 + d[i + 1];
        return match d.len() {
            3 => Some([d[0] * 17, d[1] * 17, d[2] * 17, 255]),
            6 => Some([two(0), two(2), two(4), 255]),
            8 => Some([two(0), two(2), two(4), two(6)]),
            _ => None,
        };
    }
    let inside = text.strip_prefix("rgb(").or_else(|| text.strip_prefix("rgba("))?.strip_suffix(')')?;
    let mut n = inside.split([',', ' ', '/']).filter(|p| !p.is_empty());
    let mut next = || n.next()?.parse::<u8>().ok();
    Some([next()?, next()?, next()?, 255])
}

/// "2 minutes ago", "Yesterday", "3 days ago"
pub fn ago(when: u64, now: u64) -> String {
    let some = |n: u64, what: &str| format!("{n} {what}{} ago", if n == 1 { "" } else { "s" });
    let gone = now.saturating_sub(when);
    match win::today(now).saturating_sub(win::today(when)) {
        _ if gone < 60 => "Just now".into(),
        _ if gone < 3600 => some(gone / 60, "minute"),
        0 => some(gone / 3600, "hour"),
        // Late last night is still hours ago until it's been a while.
        1 if gone < 6 * 3600 => some(gone / 3600, "hour"),
        1 => "Yesterday".into(),
        days => some(days, "day"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u64, text: &str, from: &str, when: u64, pinned: bool) -> Item {
        let head = Head { kind: Kind::Text, first: when, mark: id, from: from.into(), text: text.into(), size: [text.len() as u32, 0], cut: false, folder: false };
        Item::new((id, State { pinned, when, since: when }, head))
    }

    #[test]
    fn finds_by_every_word_in_any_order_and_case() {
        let mut all = vec![item(1, "Kitchen shelf: 82 cm wide", "Obsidian", 10, true), item(2, "cargo build --release", "Terminal", 20, false), item(3, "ÉCOLE shelf", "Firefox", 30, false)];
        sort(&mut all);
        let ids = |q: &str| find(&all, q).into_iter().map(|i| all[i].id).collect::<Vec<_>>();
        assert_eq!(ids(""), [1, 3, 2], "the pinned one is on top");
        assert_eq!(ids("shelf"), [3, 1], "the newest is first when he's looking for one");
        assert_eq!(ids("wide KITCHEN"), [1]);
        assert_eq!(ids("école"), [3]);
        assert_eq!(ids("firefox"), [3]);
        assert!(ids("invoice").is_empty());
    }

    #[test]
    fn names_and_kinds() {
        let name = |t: &str| item(1, t, "", 0, false).name();
        assert_eq!(name("\n\n  two\twords  \nmore"), "two words");
        assert_eq!(name("photo\u{202E}gpj.exe"), "photo gpj.exe");
        let look = |t: &str| item(1, t, "", 0, false).look();
        assert_eq!(look("https://slint.dev/docs"), Look::Link);
        assert_eq!(look("see https://slint.dev"), Look::Text);
        assert_eq!(look("#FF9A2E"), Look::Colour([255, 154, 46, 255]));
        assert_eq!(look("rgb(255, 154, 46)"), Look::Colour([255, 154, 46, 255]));
        assert_eq!(look("#12"), Look::Text);
        assert_eq!(look("#Überschrift"), Look::Text);
    }

    #[test]
    fn times_read_the_way_people_say_them() {
        let day = 1_798_286_400 / 86400 * 86400;
        let now = (day..day + 86400).step_by(900).find(|t| win::wall(*t) % 86400 == 43200).expect("noon here");
        assert_eq!(ago(now - 5, now), "Just now");
        assert_eq!(ago(now - 60, now), "1 minute ago");
        assert_eq!(ago(now - 3 * 3600, now), "3 hours ago");
        assert_eq!(ago(now - 20 * 3600, now), "Yesterday");
        assert_eq!(ago(now - 3 * 86400, now), "3 days ago");
        assert_eq!(ago(now + 50, now), "Just now", "the clock was put back");
    }
}
