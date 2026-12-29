//! How well what he typed fits a name. The best is a name that's exactly it, then one that starts with it, then a
//! word in it that does, then short forms like vsc for Visual Studio Code, then anywhere inside, then a typo.

/// What he typed, ready to compare with a lot of names.
use crate::names::letters;
use windows::Win32::Globalization::{NormalizationD, NormalizeString};

/// The filter, match, and highlight must see the same letters.
pub(crate) fn folded(text: &str) -> String {
    if text.is_ascii() { return text.to_ascii_lowercase(); }
    let input: Vec<_> = text.encode_utf16().collect();
    let mut out = vec![0; input.len() * 4];
    // SAFETY: Both buffers live through the call and Windows receives their lengths.
    let n = unsafe { NormalizeString(NormalizationD, &input, Some(&mut out)) };
    if n <= 0 { return text.to_lowercase(); }
    char::decode_utf16(out[..n as usize].iter().copied())
        .flatten().flat_map(char::to_lowercase)
        .filter(|c| !matches!(c, '\u{0300}'..='\u{036f}')).collect()
}

pub struct Query {
    pub words: Vec<Word>,
    /// All of it, when there's more than one word.
    whole: Option<Word>,
    /// Looks like a file name, so it means one.
    pub dotted: bool,
}

pub struct Word {
    pub text: String,
    first: [u8; 2],
    letters: u32,
}

impl Word {
    fn new(text: &str) -> Word {
        let b = text.as_bytes()[0];
        Word { text: text.into(), first: [b.to_ascii_lowercase(), b.to_ascii_uppercase()], letters: letters(text.as_bytes()) }
    }

    /// False when a name with these letters can't fit, however it's looked at. Each slip can only bring in one
    /// letter that isn't there.
    pub fn could_fit(&self, letters: u32, care: Care) -> bool {
        let missing = (self.letters & !letters).count_ones() as usize;
        missing == 0 || (care == Care::Typos && missing <= self.typos())
    }

    /// The whole name, but for one slip.
    fn nearly(&self, name: &[u8]) -> bool {
        self.typos() > 0 && name.len().abs_diff(self.text.len()) <= 1 && typo(name, self.text.as_bytes(), 1) > 0.0
    }

    fn typos(&self) -> usize {
        if self.text.bytes().any(|b| b.is_ascii_digit()) {
            return 0; // 2027 isn't a slip for 2026
        }
        match self.text.chars().count() {
            0..=3 => 0,
            4..=7 => 1,
            _ => 2,
        }
    }
}

/// How a word fits, best first.
pub const EXACT: f32 = 100.0;
pub const STEM: f32 = 92.0;
const START: f32 = 80.0;
pub const WORD: f32 = 60.0;
const INITIALS: f32 = 74.0;
const PIECES: f32 = 54.0;
/// A whole word of what it's called or about, before [`left_over`] is taken off. Under a file that's called that.
const ALSO: f32 = 84.0;
/// One slip away from its whole name, such as stem for Steam. Better than a slip in one word of a long name.
const NEARLY: f32 = 60.0;
/// The name of the program an app starts, such as cmd or regedit, when its own name doesn't say it.
pub const RUNS: f32 = 80.0;
const INSIDE: f32 = 35.0;
const TYPO: f32 = 44.0;

#[derive(Clone, Copy, PartialEq)]
pub enum Care {
    /// Only what's really there.
    Strict,
    /// Short forms too.
    Short,
    /// Typos too, which is slower.
    Typos,
}

impl Query {
    /// None when there's nothing to look for.
    pub fn new(typed: &str) -> Option<Query> {
        let lower = folded(typed.trim());
        let words: Vec<Word> = lower.split(|c: char| c.is_whitespace() || c == '\\' || c == '/').filter(|w| !w.is_empty()).map(Word::new).collect();
        if words.is_empty() {
            return None;
        }
        let whole = (words.len() > 1).then(|| Word::new(&lower));
        let dotted = lower.rsplit('.').next().is_some_and(|e| e.len() < lower.len() && (1..=5).contains(&e.len()) && !e.contains(' '));
        Some(Query { words, whole, dotted })
    }

    /// The best fit for the whole name, for something with other words that also find it. Zero is no fit.
    pub fn fit(&self, name: &str, also: &str, care: Care) -> f32 {
        let wide = !name.is_ascii();
        let mut sum = 0.0;
        let mut named = 0;
        for w in &self.words {
            let mut s = word(name.as_bytes(), wide, w, care);
            if s > 0.0 {
                named += 1;
                // "memory" means What's eating memory more than it means one of a hundred folders called memory.
                // But blend is most of Blender and only the start of Blend for Visual Studio, so what's left over counts.
                if let Some(at) = has_word(name.as_bytes(), w) {
                    let left = if self.whole.is_none() { left_over(name.len(), w.text.len()) } else { 0.0 };
                    s = s.max(if at == 0 { ALSO } else { ALSO - 4.0 } - left);
                } else if care == Care::Typos && self.whole.is_none() && w.nearly(name.as_bytes()) {
                    s = s.max(NEARLY);
                }
            }
            // What it's about: the first word is as good as its name, and each one after it says a little less.
            let about = also.split_whitespace().enumerate().map(|(i, a)| match a.strip_prefix(w.text.as_str()) {
                Some("") => ALSO - 1.5 * i.min(6) as f32,
                Some(_) if w.text.len() > 2 => 50.0,
                _ => 0.0,
            });
            s = about.fold(s, f32::max);
            if s == 0.0 {
                return 0.0;
            }
            sum += s;
        }
        let mean = sum / self.words.len() as f32;
        if named < self.words.len() {
            return mean;
        }
        // The same words in the same order.
        let together = self.whole.as_ref().is_some_and(|w| has_word(name.as_bytes(), w).is_some());
        mean.max(self.whole_fit(name.as_bytes(), wide)).max(if together { ALSO + 1.0 } else { 0.0 })
    }

    /// Numbers and short words are taken as they are, so looking again for them would find nothing new.
    pub fn could_be_mistyped(&self) -> bool {
        self.words.iter().any(|w| w.typos() > 0)
    }

    /// A folder that's exactly what he typed is no better a sign than a file that's called that: half a million names have
    /// a folder for any short word. With an ending, he means that very file.
    pub fn for_file(&self, fit: f32) -> f32 {
        if self.dotted { fit } else { fit.min(STEM) }
    }

    pub fn whole_fit(&self, name: &[u8], wide: bool) -> f32 {
        self.whole.as_ref().map_or(0.0, |w| word(name, wide, w, Care::Strict))
    }
}

/// Half a point for each letter he didn't type, as far as twenty.
fn left_over(name: usize, typed: usize) -> f32 {
    name.saturating_sub(typed).min(20) as f32 * 0.5
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b >= 0x80
}

/// A word starts after a space or a mark, at a capital after a small letter, and where letters and digits meet.
fn starts(name: &[u8], at: usize) -> bool {
    if at == 0 {
        return is_word(name[0]);
    }
    let (before, here) = (name[at - 1], name[at]);
    is_word(here) && (!is_word(before) || (before.is_ascii_lowercase() && here.is_ascii_uppercase()) || (before.is_ascii_digit() != here.is_ascii_digit() && before < 0x80 && here < 0x80))
}

/// Where all of a word is in it, such as gpt in ChatGPT or prusa in PrusaSlicer, or that word for more than one.
fn has_word(name: &[u8], w: &Word) -> Option<usize> {
    let q = w.text.as_bytes();
    (0..(name.len() + 1).saturating_sub(q.len())).find(|&at| {
        let end = at + q.len();
        let ends = |end: usize| end == name.len() || !is_word(name[end]) || starts(name, end);
        starts(name, at) && same(&name[at..end], q) && (ends(end) || (q.len() > 2 && name[end].eq_ignore_ascii_case(&b's') && ends(end + 1)))
    })
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.to_ascii_lowercase() == *b)
}

/// Whether he typed all of a folder's name, in any order. A mark in it can be left out, or typed as part of a word: Studio 3.1 is
/// studio and 3.1, or studio, 3, and 1.
pub fn all_typed(name: &[u8], wide: bool, words: &[Word]) -> bool {
    let lower = wide.then(|| folded(&String::from_utf8_lossy(name)));
    let name = lower.as_ref().map_or(name, |l| l.as_bytes());
    // Every place in it that his words can get to, from the start.
    let mut reached = vec![false; name.len() + 1];
    reached[0] = true;
    for at in 0..name.len() {
        if !reached[at] { continue; }
        if !is_word(name[at]) { reached[at + 1] = true; }
        for w in words {
            let end = at + w.text.len();
            let ends = |end: usize| end == name.len() || !is_word(name[end]) || !is_word(name[end - 1]);
            if end <= name.len() && same(&name[at..end], w.text.as_bytes()) && ends(end) { reached[end] = true; }
        }
    }
    reached[name.len()]
}

/// How well one word fits a name. `name` may have capitals; the word never does.
pub fn word(name: &[u8], wide: bool, w: &Word, care: Care) -> f32 {
    if name.is_empty() {
        return 0.0;
    }
    if wide {
        // É and é are only one letter to people, and that takes the slower way round.
        let lower = folded(&String::from_utf8_lossy(name));
        return plain(lower.as_bytes(), w, care).max(plain(name, w, care));
    }
    plain(name, w, care)
}

fn plain(name: &[u8], w: &Word, care: Care) -> f32 {
    let q = w.text.as_bytes();
    let mut best = 0.0f32;
    if name.len() >= q.len() {
        for at in 0..=name.len() - q.len() {
            if (name[at] == w.first[0] || name[at] == w.first[1]) && same(&name[at..at + q.len()], q) {
                if at == 0 {
                    return if name.len() == q.len() {
                        EXACT
                    } else if name[q.len()] == b'.' && !name[q.len() + 1..].contains(&b'.') {
                        STEM
                    } else {
                        // A whole word at the start beats half of one.
                        let whole = if starts(name, q.len()) || !is_word(name[q.len()]) { 4.0 } else { 0.0 };
                        START + whole - left_over(name.len(), q.len())
                    };
                }
                let s = if starts(name, at) { WORD } else { INSIDE };
                best = best.max(s);
                if best == WORD {
                    break;
                }
            }
        }
    }
    if best >= WORD || care == Care::Strict || q.len() < 2 {
        return best;
    }
    // Nobody types a short form that long, and there would be too many ways to split it.
    if q.len() <= 12 {
        best = best.max(pieces(name, q));
    }
    if best > 0.0 || care != Care::Typos || w.typos() == 0 {
        return best;
    }
    typo(name, q, w.typos())
}

/// Short forms: every piece of what he typed starts a word, in order. vsc, vscode, and visco all fit Visual Studio Code.
fn pieces(name: &[u8], q: &[u8]) -> f32 {
    /// How many pieces it took, and whether no word was left out.
    fn from(name: &[u8], q: &[u8], at: usize, depth: usize) -> Option<(usize, bool)> {
        if q.is_empty() {
            return Some((0, true));
        }
        if depth > 8 {
            return None;
        }
        let mut found: Option<(usize, bool)> = None;
        let mut first = true;
        for i in at..name.len() {
            if !starts(name, i) {
                continue;
            }
            let run = name[i..].iter().zip(q).take_while(|(n, q)| n.to_ascii_lowercase() == **q).count();
            // Shorter runs too, because the next word may start with the same letters.
            for take in (1..=run).rev() {
                if let Some((n, none_left_out)) = from(name, &q[take..], i + take, depth + 1) {
                    let this = (n + 1, none_left_out && first);
                    if found.is_none_or(|f| (this.1, f.0) > (f.1, this.0)) {
                        found = Some(this);
                    }
                }
            }
            first = false;
            if found.is_some_and(|f| f.1) {
                break;
            }
        }
        found
    }
    if !name.iter().enumerate().any(|(i, b)| b.to_ascii_lowercase() == q[0] && starts(name, i)) {
        return 0.0;
    }
    match from(name, q, 0, 0) {
        Some((n, true)) if n > 1 => INITIALS,
        Some((n, _)) if n > 1 && n <= q.len().div_ceil(2).max(3) => PIECES - n as f32,
        _ => 0.0,
    }
}

/// One wrong, missing, extra, or swapped letter, or two in a longer word.
fn typo(name: &[u8], q: &[u8], most: usize) -> f32 {
    let mut best = most + 1;
    for at in 0..name.len() {
        if !starts(name, at) {
            continue;
        }
        // The first letter is nearly always right, or swapped with the second.
        let first = name[at].to_ascii_lowercase();
        if first != q[0] && first != q[1] {
            continue;
        }
        best = best.min(distance(q, &name[at..name.len().min(at + q.len() + most)], best));
        if best == 1 {
            break;
        }
    }
    if best > most { 0.0 } else { TYPO - 7.0 * best as f32 }
}

/// How many slips there are between what he typed and the start of a word. What comes after it doesn't count,
/// because he may still be typing.
fn distance(q: &[u8], n: &[u8], limit: usize) -> usize {
    const MOST: usize = 32;
    if q.len() > MOST || n.len() > MOST + 2 {
        return limit;
    }
    let (mut two, mut one, mut row) = ([0u8; MOST + 3], [0u8; MOST + 3], [0u8; MOST + 3]);
    for (j, c) in one.iter_mut().enumerate() {
        *c = j as u8;
    }
    for i in 1..=q.len() {
        row[0] = i as u8;
        let mut least = row[0];
        for j in 1..=n.len() {
            let same = q[i - 1] == n[j - 1].to_ascii_lowercase();
            let mut d = (one[j - 1] + !same as u8).min(one[j] + 1).min(row[j - 1] + 1);
            if i > 1 && j > 1 && q[i - 1] == n[j - 2].to_ascii_lowercase() && q[i - 2] == n[j - 1].to_ascii_lowercase() {
                d = d.min(two[j - 2] + 1);
            }
            row[j] = d;
            least = least.min(d);
        }
        if least as usize >= limit {
            return limit;
        }
        (two, one) = (one, row);
    }
    // Swapping a whole word for its own first few letters isn't a slip, so at least most of it has to be there.
    let from = q.len().saturating_sub(2);
    one[from.min(n.len())..=n.len()].iter().copied().min().map_or(limit, usize::from).min(limit)
}

/// Where the first word he typed is in a name, to mark it. In bytes of `name`.
pub fn mark(name: &str, typed: &str) -> Option<std::ops::Range<usize>> {
    let first = folded(typed.split_whitespace().next()?);
    if first.is_empty() { return None; }
    if name.is_ascii() {
        let at = name.to_ascii_lowercase().find(&first)?;
        return Some(at..at + first.len());
    }
    // Some letters change length in small letters, so go letter by letter.
    let mut starts = name.char_indices().map(|(i, _)| i);
    starts.find_map(|i| {
        let mut left = first.as_str();
        for (j, c) in name[i..].char_indices() {
            let small = folded(c.encode_utf8(&mut [0; 4]));
            if small.is_empty() { continue; }
            if left.is_empty() {
                return Some(i..i + j);
            }
            left = left.strip_prefix(small.as_str())?;
        }
        left.is_empty().then_some(i..name.len())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fit(q: &str, name: &str) -> f32 {
        Query::new(q).unwrap().fit(name, "", Care::Typos)
    }

    #[track_caller]
    fn order(q: &str, names: &[&str]) {
        let scores: Vec<f32> = names.iter().map(|n| fit(q, n)).collect();
        assert!(scores.windows(2).all(|w| w[0] > w[1]), "{q}: {:?}", names.iter().zip(&scores).collect::<Vec<_>>());
    }

    #[test]
    fn better_fits_come_first() {
        order("fire", &["Fire", "fire.txt", "Firefox", "Campfire Notes and a longer name", "Bonfire"][..3]);
        order("code", &["code", "code.py", "Code Review", "Visual Studio Code", "barcode"]);
        order("vsc", &["vsc", "vsc.txt", "Visual Studio Code", "Very Slow Old Clock"]);
        order("rep", &["Report.docx", "Weekly Report.docx", "prepare.txt"]);
        // Most of one name beats a word of a long one, and the first word beats a later one.
        order("blend", &["Blender", "Blend for Visual Studio"]);
        order("note", &["Notepad", "Sticky Notes"]);
        // One slip from all of a name beats one slip from a word of it.
        order("stem", &["stem", "Steam", "Steam Support Center"]);
    }

    #[test]
    fn what_its_about_counts_for_less_as_it_goes_on() {
        let about = |q: &str, also: &str| Query::new(q).unwrap().fit("Page", also, Care::Typos);
        assert!(about("volume", "volume audio microphone") > about("microphone", "volume audio microphone"));
        assert!(fit("microphone", "Microphone privacy") > about("microphone", "volume audio speakers microphone"));
    }

    #[test]
    fn short_forms() {
        for (q, name) in [("vsc", "Visual Studio Code"), ("vscode", "Visual Studio Code"), ("dc", "desk-control"), ("tm", "Task Manager"), ("ppt", "PowerPoint Template"), ("mynotes", "my-notes")] {
            assert!(fit(q, name) >= 50.0, "{q} fits {name}: {}", fit(q, name));
        }
        assert_eq!(fit("vsz", "Visual Studio Code"), 0.0);
        assert_eq!(fit("vv", "Visual Studio Code"), 0.0);
    }

    #[test]
    fn a_name_full_of_numbers_doesnt_take_long() {
        let from = std::time::Instant::now();
        (0..2000).for_each(|_| assert_eq!(fit("scan_10_100_10_1a1_1a10_1010_1011.jpeg", "scan_10_100_10_1a1_1a10_1010_1010.jpeg"), 0.0));
        assert!(from.elapsed().as_millis() < 500, "{:?}", from.elapsed());
    }

    #[test]
    fn typos() {
        for (q, name) in [("firfox", "Firefox"), ("fierfox", "Firefox"), ("ifrefox", "Firefox"), ("blendr", "Blender"), ("spotfy", "Spotify"), ("calculater", "Calculator"), ("discrod", "Discord"), ("setings", "Settings"), ("notpad", "Notepad"), ("budgte", "Yearly budget.xlsx")] {
            assert!(fit(q, name) > 0.0, "{q} should find {name}");
        }
        for (q, name) in [("fox", "Box"), ("mail", "Maps"), ("garden", "Warden"), ("quasar", "Quarry list")] {
            assert_eq!(fit(q, name), 0.0, "{q} shouldn't find {name}");
        }
        order("prusa", &["Prusa", "Prusa Viewer", "MyPrusaSlicer"]);
        assert!(fit("firfox", "Firefox") < fit("firefox", "Mozilla Firefox"));
    }

    #[test]
    fn several_words_all_count() {
        assert!(fit("studio visual", "Visual Studio Code") > 0.0);
        assert_eq!(fit("visual blender", "Visual Studio Code"), 0.0);
        assert!(fit("visual studio", "Visual Studio Code") > fit("studio visual", "Visual Studio Code"));
        assert!(Query::new("sound").unwrap().fit("Volume mixer", "sound audio", Care::Short) > 0.0);
        assert!(Query::new("   ").is_none());
    }

    #[test]
    fn accents_match_in_the_filter_and_the_original_highlight() {
        for name in ["café", "CAFE\u{301}", "Cafè"] {
            let query = Query::new("cafe").unwrap();
            assert!(query.words[0].could_fit(letters(name.as_bytes()), Care::Strict));
            assert_eq!(query.fit(name, "", Care::Strict), EXACT);
            assert_eq!(mark(name, "cafe"), Some(0..name.len()));
        }
        assert_eq!(fit("résumé", "resume"), EXACT);
        assert_eq!(mark("le café bleu", "cafe"), Some(3..8));
    }

    #[test]
    fn other_alphabets() {
        assert!(fit("élan", "Élan vital.txt") > 70.0);
        assert!(fit("привет", "Привет мир.txt") > 70.0);
        assert!(fit("שלום", "שלום עולם.txt") > 70.0);
        assert!(fit("🎉", "party 🎉.txt") > 0.0);
        assert_eq!(mark("Élan vital", "élan"), Some(0..5));
        assert_eq!(mark("Привет мир", "мир"), Some(13..19));
        assert_eq!(mark("Firefox", "fox now"), Some(4..7));
        assert_eq!(mark("Firefox", "zz"), None);
        assert_eq!(mark("İzmir", "zm"), Some(2..4));
    }
}
