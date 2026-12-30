//! Search the open catalogue. Folder search uses the in-memory text only.
use super::data::{self, Books, KINDS};
use super::db::{Db, Put};

/// Where a word that starts with this comes next, whatever its case.
pub fn next(s: &str, w: &str, from: usize) -> Option<usize> {
    let (b, w) = (s.as_bytes(), w.as_bytes());
    let (&first, n) = (w.first()?, w.len());
    let mut at = from;
    while at + n <= b.len() {
        at += memchr::memchr2(first.to_ascii_lowercase(), first.to_ascii_uppercase(), &b[at..=b.len() - n])?;
        if b[at..at + n].eq_ignore_ascii_case(w) && (at == 0 || !(b[at - 1].is_ascii_alphanumeric() || b[at - 1] >= 0x80)) { return Some(at) }
        at += 1;
    }
    None
}

/// The words he means: a question's small words go, unless they're all there is, and so does the end of "Rocker's" or "rivals".
pub fn asked(q: &str) -> Vec<String> {
    const SMALL: [&str; 30] = ["a", "an", "and", "about", "any", "are", "did", "do", "does", "for", "have", "how", "i", "in", "is", "it", "know", "me", "of", "on", "or", "our", "s", "that", "the", "to", "us", "we", "what", "which"];
    let all: Vec<String> = q.to_lowercase().split(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))).map(|w| w.trim_matches(['-', '.', '/', '_'])).filter(|w| !w.is_empty()).map(str::to_owned).collect();
    let some: Vec<String> = all.iter().filter(|w| !SMALL.contains(&w.as_str())).cloned().collect();
    let mut v: Vec<String> = if some.is_empty() { all } else { some }.into_iter().map(|w| if w.len() > 4 && w.ends_with('s') && !w.ends_with("ss") { w[..w.len() - 1].into() } else { w }).collect();
    let mut seen = std::collections::HashSet::new();
    v.retain(|w| seen.insert(w.clone()));
    v
}

#[derive(Default)]
pub struct Found {
    pub asked: String,
    /// The ones named like it first, then the ones with the words inside, and last whatever is set aside or gone.
    pub hits: Vec<u32>,
    /// What was looked for in the end, for marking it on the page.
    pub words: Vec<String>,
    /// A slip that was put right: what he typed, and what was looked for.
    pub fixed: Option<(String, String)>,
    /// The words inside have been searched too.
    pub done: bool,
    pub trouble: String,
}

/// One read-only connection on the search thread. No statement (or transaction) spans
/// keystrokes. Give the file back after the burst, on a new catalogue, or on any error.
#[derive(Default)]
pub struct Index {
    db: Option<Db>,
    books: std::sync::Weak<Books>,
    #[cfg(test)]
    pub(super) opens: usize,
}

impl Index {
    fn inside(&mut self, b: &std::sync::Arc<Books>, words: &[String]) -> Result<Vec<u32>, String> {
        if words.is_empty() { return Ok(vec![]) }
        if let Some(local) = &b.local {
            self.db = None;
            return Ok(local.matches(words))
        }
        if data::closed() { self.db = None; return Err("the Library is closed".into()) }
        if self.db.is_none() || self.books.as_ptr() != std::sync::Arc::as_ptr(b) {
            self.db = None;
            self.db = Some(Db::open(&data::index())?);
            self.books = std::sync::Arc::downgrade(b);
            #[cfg(test)]
            { self.opens += 1 }
        }
        let result = inside(self.db.as_ref().unwrap(), b, words);
        if result.is_err() { self.db = None }
        result
    }
}

/// Tells what it finds twice: by name at once, and then with the words inside.
pub fn find(index: &mut Index, b: &std::sync::Arc<Books>, q: &str, mut tell: impl FnMut(Found)) {
    let words = asked(q);
    let named = names(b, &words);
    if !named.is_empty() { tell(Found { asked: q.into(), hits: order(b, &named, &[]), words: words.clone(), ..Default::default() }) }
    let (inside, trouble) = match index.inside(b, &words) { Ok(v) => (v, String::new()), Err(e) => (vec![], e) };
    let mut f = Found { asked: q.into(), hits: order(b, &named, &inside), words, fixed: None, done: true, trouble };
    if f.hits.is_empty() && f.trouble.is_empty() {
        // One slip is forgiven, in the first word nothing has.
        let bad = f.words.iter().position(|w| w.len() > 3 && names(b, std::slice::from_ref(w)).is_empty() && index.inside(b, std::slice::from_ref(w)).is_ok_and(|v| v.is_empty()));
        if let Some((i, w)) = bad.and_then(|i| Some((i, near(b, &f.words[i]).or_else(|| near_body(index.db.as_ref()?, b, &f.words[i]))?))) {
            let mut words = f.words.clone();
            let was = std::mem::replace(&mut words[i], w.clone());
            let hits = order(b, &names(b, &words), &index.inside(b, &words).unwrap_or_default());
            if !hits.is_empty() { (f.hits, f.words, f.fixed) = (hits, words, Some((was, w))) }
        }
    }
    tell(f)
}


/// The pieces with every word in their name, their answer, or where they belong, with how well each fits.
pub fn names(b: &Books, words: &[String]) -> Vec<(u32, u32)> {
    if words.is_empty() { return vec![] }
    // Looked at once for each word, not once for each piece.
    let has = |all: &[String], w: &str| -> Vec<bool> { all.iter().map(|s| next(s, w, 0).is_some()).collect() };
    let of: Vec<_> = words.iter().map(|w| (has(&b.subjects, w), has(&b.projects, w), KINDS.map(|k| next(k.1, w, 0).is_some()))).collect();
    b.pieces.iter().enumerate().filter_map(|(i, p)| {
        if p.private { return None }
        let mut score = 0;
        for (w, (s, j, k)) in words.iter().zip(&of) {
            let title = match next(&p.title, w, 0) { Some(0) => 60, Some(_) => 45, None => 0 };
            let home = (s[p.subject as usize] || j[p.project as usize] || (b.local.is_none() && k[p.kind])) as u32 * 14;
            let answer = next(&p.answer, w, 0).is_some() as u32 * 14;
            if title + home + answer == 0 { return None }
            score += title + home + answer;
        }
        Some((i as u32, score))
    }).collect()
}

/// What the index is asked. Each word is quoted, so nothing he types is taken for a command.
fn question(words: &[String]) -> String {
    // The last one may be half typed. A letter or two would match nearly everything, so those have to be whole words.
    words.iter().enumerate().map(|(i, w)| format!("\"{}\"{}", w.replace('"', ""), if i + 1 == words.len() && w.chars().count() > 2 { "*" } else { "" })).collect::<Vec<_>>().join(" ")
}

/// The pieces with every word inside. One that's private, or that only its name shows of, is never found by them: finding it
/// would say what's in it.
fn inside(db: &Db, b: &Books, words: &[String]) -> Result<Vec<u32>, String> {
    if words.is_empty() { return Ok(vec![]) }
    let mut v = vec![];
    db.each("select rowid from fts where fts match ?", &[Put::S(&question(words))], |r| if let Some(i) = b.at.get(&r.n(0)) { let p = &b.pieces[*i as usize]; if !p.shut() && data::still_checked(std::path::Path::new(&p.path), &p.sha) { v.push(*i) } })?;
    Ok(v)
}

/// The best first. Among equals it's the ones agents open most, and then the newest, which is the order they're in already.
fn order(b: &Books, named: &[(u32, u32)], inside: &[u32]) -> Vec<u32> {
    let known: std::collections::HashSet<u32> = named.iter().map(|n| n.0).collect();
    let last = |p: &data::Piece| (p.gone, p.aside);
    let mut v: Vec<_> = named.iter().copied().chain(inside.iter().filter(|i| !known.contains(i)).map(|i| (*i, 0))).map(|(i, s)| { let p = &b.pieces[i as usize]; (last(p), std::cmp::Reverse((s, p.used().meant(2).min(20))), i) }).collect();
    v.sort_unstable();
    v.into_iter().map(|x| x.2).collect()
}

/// The word in a title that's one slip away from this one.
fn near(b: &Books, w: &str) -> Option<String> {
    b.pieces.iter().filter(|p| !p.private).flat_map(|p| p.title.split(|c: char| !c.is_alphanumeric())).chain(b.projects.iter().flat_map(|p| p.split(' '))).filter(|t| t.len() > 3)
        .map(str::to_lowercase).find(|t| t != w && crate::find::slips(t.as_bytes(), w.as_bytes()))
}

/// Only after a miss, sample a bounded number of hits for the beginning
/// of the word. Ask for snippets only for still-approved, readable rows.
/// A common prefix must never turn a typo into a scan of every report.
fn near_body(db: &Db, b: &Books, word: &str) -> Option<String> {
    if !(5..=48).contains(&word.len()) || !word.bytes().all(|c| c.is_ascii_alphabetic()) { return None }
    let prefix = &word[..(word.len() - 2).min(4)];
    let query = format!("body : \"{prefix}\"*");
    let mut candidates = Vec::new();
    db.each("select rowid from fts where fts match ? limit 12", &[Put::S(&query)], |r| candidates.push(r.n(0))).ok()?;
    for id in candidates {
        let Some(i) = b.at.get(&id) else { continue };
        let p = &b.pieces[*i as usize];
        if p.hidden() || p.gone || p.shut() || !data::still_checked(std::path::Path::new(&p.path), &p.sha) { continue }
        let mut found = None;
        db.each("select snippet(fts,-1,'','',' ',12) from fts where rowid=? and fts match ?", &[Put::N(id), Put::S(&query)], |r| {
            found = r.s(0).split(|c: char| !c.is_alphanumeric())
                .filter(|t| t.len().abs_diff(word.len()) <= 1)
                .map(str::to_ascii_lowercase)
                .find(|t| t.starts_with(prefix) && t != word && crate::find::slips(t.as_bytes(), word.as_bytes()));
        }).ok()?;
        if found.is_some() { return found }
    }
    None
}

/// The words round a place, from a sentence's start if one is near, and never cut in the middle of a letter.
pub fn around(s: &str, at: usize, before: usize, after: usize) -> String {
    let mut a = if at <= before { 0 } else { let from = s.ceil_char_boundary(at - before); s[from..at].rfind([' ', '\n']).filter(|_| s[from..at].len() > 4).map_or(from, |_| from + s[from..at].find(' ').unwrap_or(0) + 1) };
    if let Some(i) = s[a..at].rfind(". ") { a += i + 2 }
    let mut z = s.floor_char_boundary((at + after).min(s.len()));
    if z < s.len() { if let Some(i) = s[at..z].rfind(' ') { z = at + i } }
    format!("{}{}{}", if a > 0 && !s[..a].ends_with(". ") { "… " } else { "" }, s[a..z].trim(), if z < s.len() { "…" } else { "" })
}

/// One line from inside the piece that says it, without its markup.
pub fn line(text: &str, title: &str, words: &[String]) -> Option<String> {
    let mut best: Option<(i32, String)> = None;
    for w in words {
        let mut at = 0;
        for _ in 0..6 {
            let Some(i) = next(text, w, at) else { break };
            at = i + w.len();
            let a = text[..i].rfind(['\n', '|']).map_or(0, |a| a + 1);
            let z = text[i..].find(['\n', '|']).map_or(text.len(), |z| i + z);
            let l = bare(&text[a..z]);
            let Some(j) = next(&l, w, 0) else { continue };
            // His words are marked in the title already.
            if l == title { continue }
            // A line of real words, with as many of his as it can hold.
            let odd = l.chars().filter(|c| matches!(c, '/' | '\\' | '=' | '{' | '}' | ';')).count() as i32;
            let k = 40 * words.iter().filter(|w| next(&l, w, 0).is_some()).count() as i32 + l.len().min(120) as i32 / 4 - 6 * odd - if text[a..z].starts_with('#') { 20 } else { 0 };
            if best.as_ref().is_none_or(|b| k > b.0) { best = Some((k, around(&l, j, 50, 170))) }
        }
    }
    best.map(|b| b.1)
}

/// Markdown's marks taken out of one line.
pub fn bare(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut c = s.trim().trim_start_matches(['#', '>', '-', '*', ' ']).chars().peekable();
    while let Some(k) = c.next() {
        match k {
            '*' | '`' => {}
            '[' => {}
            '!' if c.peek() == Some(&'[') => {}
            ']' => if c.peek() == Some(&'(') { for k in c.by_ref() { if k == ')' { break } } },
            k => o.push(k),
        }
    }
    o.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A line cut where his words are, so they can be marked. A mark runs to the end of its word.
pub fn cut(s: &str, words: &[String]) -> Vec<(String, bool)> {
    let (mut v, mut at) = (vec![], 0);
    while let Some((i, n)) = words.iter().filter_map(|w| next(s, w, at).map(|i| (i, w.len()))).min_by_key(|m| (m.0, std::cmp::Reverse(m.1))) {
        let end = s[i + n..].find(|c: char| !c.is_alphanumeric()).map_or(s.len(), |e| i + n + e);
        if i > at { v.push((s[at..i].to_owned(), false)) }
        v.push((s[i..end].to_owned(), true));
        at = end;
        if v.len() > 12 { break }
    }
    if at < s.len() { v.push((s[at..].to_owned(), false)) }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::data::Piece;

    fn books(v: &[&str]) -> Books {
        let mut b = Books { subjects: vec!["Boats".into()], projects: vec!["Harbor".into()], ..Default::default() };
        for (i, t) in v.iter().enumerate() { b.at.insert(i as i64, i as u32); b.pieces.push(Piece { id: i as i64, title: (*t).into(), ..Default::default() }) }
        b
    }
    const V: [&str; 4] = ["Notes on rivals", "Rival masts, with hairline cracks", "Collars", "Ropes"];
    fn titles(q: &str) -> Vec<&'static str> { let b = books(&V); order(&b, &names(&b, &asked(q)), &[]).into_iter().map(|i| V[i as usize]).collect() }

    #[test]
    fn a_question_finds_what_a_word_would() {
        assert_eq!(titles("what do we know about Harbor's rivals"), [V[1], V[0]]);
        assert_eq!(titles("rivals"), titles("RIVAL"));
    }
    #[test]
    fn a_word_is_found_from_its_start_only() { assert_eq!(titles("hair"), [V[1]]); assert!(titles("asts").is_empty()) }
    #[test]
    fn every_word_has_to_be_there() { assert_eq!(titles("rival cracks"), [V[1]]); assert!(titles("collars cracks").is_empty()) }
    #[test]
    fn named_ones_come_before_the_words_inside_and_old_copies_last() {
        let mut b = books(&V);
        b.pieces[0].aside = true;
        assert_eq!(order(&b, &[(0, 60), (1, 45)], &[0, 1, 2]), [1, 2, 0]);
    }
    #[test]
    fn a_slip_is_near_a_word_in_a_title() { assert_eq!(near(&books(&V), "colars").as_deref(), Some("collars")); assert!(near(&books(&V), "zzzzz").is_none()) }
    #[test]
    fn what_he_types_is_never_a_command() { assert_eq!(question(&asked("a\" OR b* NEAR(c)")), "\"b\" \"near\" \"c\"") }
    #[test]
    fn marks_and_lines_survive_odd_letters() {
        let w = vec!["é".to_owned(), "hair".into()];
        assert_eq!(cut("Naïve hairline — ok", &w), [("Naïve ".into(), false), ("hairline".into(), true), (" — ok".into(), false)]);
        for i in 0..40 { let s = "ééé ééé hair “quoted” — ééé ééé".repeat(3); let _ = around(&s, next(&s, "hair", 0).unwrap(), i, i + 4); }
        assert_eq!(line("# Hair\n| x | **The** [hair](a.md) is `red` |", "Hair", &w).unwrap(), "The hair is red");
    }
}
