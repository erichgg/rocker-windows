//! Finds cards by name. Every word typed has to be in the name, and from three letters on, one slip is allowed:
//! a letter wrong, missing, extra, or two swapped.

use crate::tree::{Tree, What, Words};
use std::sync::{Arc, OnceLock};

/// Each name, and what goes first when several fit as well: projects, whatever's at work, chats and jobs, then files,
/// the newest first. A map comes every few seconds and he rarely searches, so the names are only written out for searching
/// the first time he types something.
#[derive(Default)]
pub struct Finder { of: Vec<Entry>, names: OnceLock<Vec<Vec<u8>>> }

type Entry = (Option<Arc<Words>>, bool, u8, i64);

/// Lower case letters and numbers; anything else is a space. An accent is dropped, so "cafe" finds "café".
fn plain(s: &str) -> Vec<u8> {
    s.chars().map(|c| match c {
        c if c.is_ascii_alphanumeric() => c.to_ascii_lowercase() as u8,
        'à'..='å' | 'À'..='Å' => b'a', 'è'..='ë' | 'È'..='Ë' => b'e', 'ì'..='ï' => b'i', 'ò'..='ö' | 'Ò'..='Ö' => b'o', 'ù'..='ü' | 'Ù'..='Ü' => b'u', 'ç' => b'c', 'ñ' => b'n',
        _ => b' ',
    }).collect()
}

/// Whether `w` starts at `at` in `n` with one slip, and never more.
pub fn slips(n: &[u8], w: &[u8]) -> bool {
    let same = n.iter().zip(w).take_while(|(a, b)| a == b).count();
    if same == w.len() { return true }
    let (n, w) = (&n[same..], &w[same..]);
    let on = |n: &[u8], w: &[u8]| n.starts_with(w);
    // Wrong, missing from what was typed, extra in what was typed, or swapped.
    !n.is_empty() && on(&n[1..], &w[1..]) || !n.is_empty() && on(&n[1..], w) || on(n, &w[1..])
        || n.len() > 1 && w.len() > 1 && n[0] == w[1] && n[1] == w[0] && on(&n[2..], &w[2..])
}

impl Finder {
    pub fn new(t: &Tree) -> Finder {
        Finder { names: OnceLock::new(), of: t.nodes.iter().map(Finder::entry).collect() }
    }
    fn entry(n: &crate::tree::Node) -> Entry {
            let first = match n.what { What::Project | What::Area => 0, _ if n.gone => 6, _ if n.state != crate::tree::State::Quiet => 1, What::Chat | What::Session | What::Helper | What::Far | What::Job => 2, What::Folder => 3, What::Picture | What::Page | What::File => 4, _ => 5 };
            // A list isn't a thing: what's in it is found by itself. A private name says nothing, so it isn't found by it.
            let named = !(n.hidden || matches!(n.what, What::List | What::Pc) || n.name == "Private chat");
            (named.then(|| n.words.clone()), n.what == What::Job, first, -n.time)
    }
    fn written((w, job, ..): &Entry) -> Vec<u8> { match w { None => vec![], Some(w) if *job => plain(&format!("{} {}", w.name, w.say)), Some(w) => plain(w.searchable()) } }
    /// One card says something else.
    pub fn hear(&mut self, t: &Tree, i: u32) {
        let i = i as usize;
        if i >= self.of.len() { return }
        self.of[i] = Finder::entry(&t.nodes[i]);
        if let Some(names) = self.names.get_mut() { names[i] = Finder::written(&self.of[i]) }
    }
    fn names(&self) -> &[Vec<u8>] {
        self.names.get_or_init(|| self.of.iter().map(Finder::written).collect())
    }

    /// How well a name fits: 0 is the whole name, then the start of a word, inside a word, and last
    /// a word with one slip. None if it doesn't.
    fn fit(n: &[u8], words: &[&[u8]], whole: &[u8]) -> Option<u32> {
        if n == whole { return Some(0) }
        let mut worst = 2;
        for w in words {
            let starts = |at: usize| at == 0 || n[at - 1] == b' ';
            let mut best = 9;
            for at in 0..n.len() {
                if n[at..].starts_with(w) { best = best.min(if starts(at) { 2 } else { 3 }) }
                // A slip only counts from the start of a word, or everything would match.
                else if w.len() >= 3 && starts(at) && slips(&n[at..], w) { best = best.min(4) }
            }
            if best == 9 { return None }
            if best > 2 { worst = worst.max(best) }
        }
        Some(worst)
    }

    /// Recheck a saved Find against a project that has just turned private,
    /// including the same punctuation normalization and spelling tolerance.
    pub(crate) fn matched_project(text: &str, typed: &str) -> bool {
        let q = plain(typed.trim());
        let words: Vec<_> = q.split(|b| *b == b' ').filter(|w| !w.is_empty()).collect();
        !words.is_empty() && Self::fit(&plain(text), &words, &q).is_some()
    }

    /// Every name that fits, best first, and in the tree's own order after that.
    pub fn find(&self, typed: &str) -> Vec<u32> {
        let q = plain(typed.trim());
        let words: Vec<&[u8]> = q.split(|b| *b == b' ').filter(|w| !w.is_empty()).collect();
        if words.is_empty() { return vec![] }
        let mut hits: Vec<(u32, u8, i64, u32)> = self.names().iter().zip(&self.of).enumerate().filter(|(_, (name, _))| !name.is_empty()).filter_map(|(i, (name, n))| {
            let f = Self::fit(name, &words, &q)?;
            // A caption can find a related card, but Enter should open the project
            // itself. Keep a project prefix ahead of a folder with that exact name.
            let rank = if n.2 == 0 && f <= 2 {
                match &n.0 {
                    Some(w) if plain(w.title()) == q => 0,
                    Some(w) if plain(&w.name) == q => 1,
                    _ => 2,
                }
            } else if f == 0 { 2 } else { f + 1 };
            Some((rank, n.2, n.3, i as u32))
        }).collect();
        // What's gone from the disk goes last, however well it fits.
        hits.sort_by_key(|h| (h.1 == 6, *h));
        // With only three letters, or a long list, slips are left out unless nothing fits as typed.
        let few = words.iter().any(|w| w.len() == 3) || hits.len() > 40;
        if few && hits.iter().any(|h| h.0 < 5 && h.1 != 6) { hits.retain(|h| h.0 < 5) }
        hits.into_iter().map(|h| h.3).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::{Kind, NONE};

    fn names(typed: &str) -> Vec<String> {
        let mut t = Tree::default();
        let pc = t.add(NONE, "pc", What::Pc, Kind::Pc, "This PC".into(), 0.);
        let p = t.add(pc, "p", What::Project, Kind::Project, "cider.ai".into(), 0.);
        t.add(p, "f", What::Folder, Kind::Folder, "cider".into(), 0.);
        for (i, (n, time, gone)) in [("Old freeze notes", 1, false), ("Catch the next freeze", 9, false), ("freeze", 20, true), ("Tree house", 30, false), ("Private chat", 5, false)].into_iter().enumerate() {
            let k = t.add(p, &format!("c{i}"), if gone { What::File } else { What::Chat }, Kind::Chat, n.into(), 0.);
            (t.nodes[k as usize].time, t.nodes[k as usize].gone) = (time, gone);
        }
        Finder::new(&t).find(typed).into_iter().map(|i| t.nodes[i as usize].name.clone()).collect()
    }

    #[test]
    fn a_project_comes_before_a_folder_called_exactly_that() { assert_eq!(names("cider"), ["cider.ai", "cider"]) }
    #[test]
    fn the_newest_first_and_what_is_gone_last() { assert_eq!(names("fre"), ["Catch the next freeze", "Old freeze notes", "freeze"]) }
    #[test]
    fn one_slip_is_forgiven_when_nothing_fits_as_typed() {
        assert_eq!(names("cdier"), ["cider.ai", "cider"]);
        assert_eq!(names("hause"), ["Tree house"]);
        assert_eq!(names("hoxxe"), Vec::<String>::new());
    }
    #[test]
    fn a_private_chat_is_not_found_by_its_name() { assert!(names("private").is_empty()) }
}
