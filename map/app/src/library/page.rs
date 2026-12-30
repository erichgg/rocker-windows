//! A report cut into the parts the reader draws: headings, paragraphs, lists, tables, code, and pictures. Slint draws the
//! words of one part with bold, code, and links in them, so each part's words are written again as the little
//! Markdown it takes, with everything else made safe.

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::path::{Path, PathBuf};

/// The longest file it reads whole, in bytes.
const MOST: u64 = 900_000;

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Words { pub md: String, pub plain: String }

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Head(u8, Words),
    Para(Words),
    Item(u8, String, Words),
    Quote(Words),
    Code(String),
    /// A table's row, whether it's the heading, how wide each column is and the letters it has to have room for, and a picture
    /// that goes with it.
    Row { cells: Vec<Words>, head: bool, wide: std::sync::Arc<[(f32, f32)]>, picture: Option<PathBuf>, pictured: bool },
    Picture(PathBuf, String),
    Rule,
}
impl Block {
    pub fn plain(&self) -> String {
        match self {
            Block::Head(_, w) | Block::Para(w) | Block::Item(_, _, w) | Block::Quote(w) => w.plain.clone(),
            Block::Code(s) => s.clone(),
            Block::Row { cells, .. } => cells.iter().map(|c| c.plain.as_str()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(". "),
            Block::Picture(_, s) => s.clone(),
            Block::Rule => String::new(),
        }
    }
}

/// Nothing in these words can be taken for markup.
pub fn safe(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 8);
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    for (i, c) in s.char_indices() {
        // Slint keeps this one letter for itself.
        if c == '\u{e541}' { continue }
        let first = i == 0 && matches!(c, '#' | '+' | '-' | '=' | '>');
        let numbered = digits > 0 && i == digits && matches!(c, '.' | ')');
        if first || numbered || matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '~' | '&') { o.push('\\') }
        o.push(c);
    }
    o
}

fn is_picture(p: &str) -> bool { p.rsplit_once('.').is_some_and(|(_, e)| crate::pictures::is(&e.to_ascii_lowercase())) }

/// Where a link in this file points, if that's on this PC.
pub fn local(from: &Path, link: &str) -> Option<PathBuf> {
    let l = link.split(['#', '?']).next().unwrap_or("");
    if l.is_empty() || l.contains("://") && !l.starts_with("file://") || l.starts_with("mailto:") { return None }
    let l = percent(l.strip_prefix("file:///").unwrap_or(l));
    let p = Path::new(&l);
    let whole = if p.is_absolute() { p.to_path_buf() } else { from.parent()?.join(p) };
    let mut out = PathBuf::new();
    for c in whole.components() { match c { std::path::Component::ParentDir => { out.pop(); } std::path::Component::CurDir => {} c => out.push(c) } }
    Some(out)
}

/// Pick the first image reference the Markdown reader understands. It performs no file reads.
/// An unapproved first image must never silently expose a later one.
pub(super) fn first_image(file:&Path, bytes:&[u8])->Option<PathBuf> {
    if !matches!(file_type(file).ok()?.as_str(),"md"|"markdown"|"") || bytes.contains(&0) {return None}
    let text=std::str::from_utf8(bytes).ok()?.trim_start_matches('\u{feff}');
    let text=text.strip_prefix("---").and_then(|s|s.split_once("\n---")).filter(|(h,_)|h.lines().all(|l|l.trim().is_empty() || l.contains(':') || l.starts_with([' ','-']))).map_or(text,|(_,r)|r);
    for event in Parser::new_ext(text,Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS) {
        let dest=match event {
            Event::Start(Tag::Image{dest_url,..})=>dest_url,
            Event::Start(Tag::Link{dest_url,..}) if is_picture(&dest_url)=>dest_url,
            _=>continue,
        };
        let raw=percent(&dest);
        if raw.starts_with(['\\','/']) || raw.contains('\0') || raw.contains("://") && !raw.starts_with("file:///") || raw.starts_with("data:") {return None}
        let path=local(file,&dest)?;
        return is_picture(&path.to_string_lossy()).then_some(path)
    }
    None
}

/// What's in the place of a picture nobody has looked at, and of one that isn't there. It never says which, or what it's called.
pub const HELD: &str = "Picture not checked yet";

/// A picture this file names, if somebody has looked at that exact one. Every picture on a page or a shelf comes through here,
/// before its size or anything else of it is read. One on another PC or on the web is never fetched.
pub fn picture(from: &Path, link: &str) -> Option<PathBuf> {
    if from.as_os_str().is_empty() { return None }
    let p = local(from, link).filter(|p| is_picture(&p.to_string_lossy()) && !p.to_string_lossy().starts_with(['/', '\\']))?;
    super::data::picture_checked(&p).then_some(p)
}

/// Whether a web address is on the web, and not this PC or another one here. That's a name with a dot and a word at its end:
/// numbers can be written many ways, and one of them is this PC.
pub fn on_the_web(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")) else { return false };
    let host = rest.split(['/', '\\', '?', '#']).next().unwrap_or("").rsplit('@').next().unwrap_or("").to_ascii_lowercase();
    let host = host.rsplit_once(':').filter(|(_, n)| n.chars().all(|c| c.is_ascii_digit())).map_or(host.as_str(), |x| x.0).trim_end_matches('.');
    let Some((name, end)) = host.rsplit_once('.') else { return false };
    !name.is_empty() && host.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_')) && (end.starts_with("xn--") || end.len() > 1 && end.chars().all(|c| c.is_ascii_alphabetic()))
        && !matches!(end, "localhost" | "local" | "lan" | "internal" | "home" | "test")
}

fn percent(s: &str) -> String {
    let (b, mut o, mut i) = (s.as_bytes(), vec![], 0);
    while i < b.len() {
        match (b[i] == b'%').then(|| s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten() { Some(v) => { o.push(v); i += 3 } None => { o.push(b[i]); i += 1 } }
    }
    String::from_utf8_lossy(&o).into_owned()
}

/// Reads a file into parts. The error is what the reader says instead.
pub fn open(p: &Path) -> Result<Vec<Block>, String> {
    let end = file_type(p)?;
    if p.is_dir() { return Err("This is a folder.".into()) }
    if !p.exists() { return Err("The file isn't there any more.".into()) }
    let Some(s) = crate::thumbs::words(p, MOST) else { return Err("This kind of file can't be shown here.".into()) };
    Ok(parts(&end, &s, p))
}

/// No second read, including for HTML. A name-only report never resolves a local image.
pub fn checked(p: &Path, bytes: &[u8]) -> Result<Vec<Block>, String> {
    let end = file_type(p)?;
    if bytes.contains(&0) { return Err("This kind of file can't be shown here.".into()) }
    let s = String::from_utf8_lossy(bytes);
    Ok(parts(&end, s.trim_start_matches('\u{feff}'), Path::new("")))
}

fn file_type(p: &Path) -> Result<String, String> {
    let name = p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let end = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if name.starts_with(".env") || matches!(end.as_str(), "key" | "pem" | "pfx" | "db" | "sqlite") { return Err("This one isn't shown here.".into()) }
    Ok(end)
}

pub(super) fn parts(end: &str, s: &str, p: &Path) -> Vec<Block> {
    match end {
        "md" | "markdown" | "" => markdown(s, p),
        "txt" | "html" | "htm" => s.lines().map(str::trim).filter(|l| !l.is_empty()).map(|l| Block::Para(Words { md: safe(l), plain: l.into() })).collect(),
        // A few lines at a time, so a long script scrolls as easily as a short one.
        _ => s.lines().collect::<Vec<_>>().chunks(24).map(|c| Block::Code(c.join("\n"))).collect(),
    }
}

#[derive(Default)]
struct Now { w: Words, links: Vec<String>, picture: Option<PathBuf>, skip: usize }
impl Now {
    fn text(&mut self, s: &str) {
        if self.skip > 0 { return }
        self.w.md += &if self.w.md.is_empty() { safe(s) } else { safe(&format!(" {s}"))[1..].to_owned() };
        self.w.plain += s;
    }
    fn held(&mut self) { let gap = !self.w.plain.is_empty() && !self.w.plain.ends_with(' '); self.text(&format!("{}{HELD}", if gap { " " } else { "" })) }
    fn mark(&mut self, s: &str) { if self.skip == 0 { self.w.md += s } }
    fn take(&mut self) -> Words {
        let mut w = std::mem::take(&mut self.w);
        w.plain = w.plain.trim().into();
        let end = w.md.trim_end_matches(' ').len();
        w.md.truncate(end);
        w
    }
}

pub fn markdown(s: &str, file: &Path) -> Vec<Block> {
    // What a skill or a note says about itself, before its first line.
    let s = s.strip_prefix("---").and_then(|r| r.split_once("\n---")).filter(|(h, _)| h.lines().all(|l| l.trim().is_empty() || l.contains(':') || l.starts_with([' ', '-']))).map_or(s, |(_, r)| r);
    let mut out = vec![];
    let mut now = Now::default();
    let mut lists: Vec<Option<u64>> = vec![];
    let mut mark: Option<String> = None;
    let (mut quote, mut code) = (0, None::<String>);
    let mut table: Vec<(Vec<Words>, Option<PathBuf>)> = vec![];
    let mut head_done = false;
    let flush = |now: &mut Now, out: &mut Vec<Block>, lists: &[Option<u64>], mark: &mut Option<String>, quote: i32| {
        let w = now.take();
        let picture = now.picture.take();
        if !w.plain.is_empty() {
            out.push(if !lists.is_empty() { Block::Item(lists.len() as u8 - 1, mark.take().unwrap_or_default(), w) } else if quote > 0 { Block::Quote(w) } else { Block::Para(w) });
        }
        if let Some(p) = picture { out.push(Block::Picture(p, String::new())) }
    };
    for e in Parser::new_ext(s, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS) {
        match e {
            Event::Start(Tag::Heading { .. }) => flush(&mut now, &mut out, &lists, &mut mark, quote),
            Event::End(TagEnd::Heading(l)) => { now.picture = None; let w = now.take(); out.push(Block::Head(match l { HeadingLevel::H1 => 1, HeadingLevel::H2 => 2, HeadingLevel::H3 => 3, _ => 4 }, w)) }
            Event::End(TagEnd::Paragraph) => flush(&mut now, &mut out, &lists, &mut mark, quote),
            Event::Start(Tag::BlockQuote(_)) => quote += 1,
            Event::End(TagEnd::BlockQuote(_)) => quote -= 1,
            Event::Start(Tag::List(n)) => { flush(&mut now, &mut out, &lists, &mut mark, quote); lists.push(n) }
            Event::End(TagEnd::List(_)) => { lists.pop(); }
            Event::Start(Tag::Item) => mark = Some(match lists.last_mut() { Some(Some(n)) => { *n += 1; format!("{}.", *n - 1) } _ => "•".into() }),
            Event::End(TagEnd::Item) => { flush(&mut now, &mut out, &lists, &mut mark, quote); mark = None }
            Event::Start(Tag::CodeBlock(_)) => { flush(&mut now, &mut out, &lists, &mut mark, quote); code = Some(String::new()) }
            Event::End(TagEnd::CodeBlock) => if let Some(c) = code.take() { for part in c.trim_end().lines().collect::<Vec<_>>().chunks(24) { out.push(Block::Code(part.join("\n"))) } },
            Event::Start(Tag::Table(_)) => { flush(&mut now, &mut out, &lists, &mut mark, quote); table.clear(); head_done = false }
            Event::Start(Tag::TableHead | Tag::TableRow) => table.push((vec![], None)),
            Event::End(TagEnd::TableHead) => head_done = true,
            Event::End(TagEnd::TableCell) => {
                let p = now.picture.take();
                let w = now.take();
                if let Some(r) = table.last_mut() { r.0.push(w); if head_done { r.1 = r.1.take().or(p) } }
            }
            Event::End(TagEnd::Table) => rows(std::mem::take(&mut table), &mut out),
            Event::Start(Tag::Strong) | Event::End(TagEnd::Strong) => now.mark("**"),
            Event::Start(Tag::Emphasis) | Event::End(TagEnd::Emphasis) => now.mark("*"),
            Event::Start(Tag::Strikethrough) | Event::End(TagEnd::Strikethrough) => now.mark("~~"),
            Event::Start(Tag::Link { dest_url, .. }) => {
                // A link to a picture on this PC becomes the picture itself.
                let here = is_picture(&dest_url) && !dest_url.starts_with("http");
                let p = here.then(|| picture(file, &dest_url)).flatten();
                if here && (p.is_none() || now.picture.is_none()) { if p.is_some() { now.picture = p } else { now.held() } now.links.push(String::new()); now.skip += 1 }
                else { now.mark("["); now.links.push(dest_url.replace(['<', '>', '\n'], "")) }
            }
            Event::End(TagEnd::Link) => match now.links.pop() { Some(l) if l.is_empty() => now.skip = now.skip.saturating_sub(1), Some(l) => now.mark(&format!("](<{l}>)")), None => {} },
            Event::Start(Tag::Image { dest_url, .. }) => { match picture(file, &dest_url) { Some(p) => now.picture = Some(p), None => now.held() } now.skip += 1; now.links.push(String::new()) }
            Event::End(TagEnd::Image) => { now.links.pop(); now.skip = now.skip.saturating_sub(1) }
            Event::Text(t) => match &mut code { Some(c) => c.push_str(&t), None => now.text(&t) },
            Event::Code(t) => if now.skip == 0 {
                let fence = "`".repeat(t.split(|c| c != '`').map(str::len).max().unwrap_or(0) + 1);
                let gap = if t.starts_with('`') || t.ends_with('`') { " " } else { "" };
                now.w.md += &format!("{fence}{gap}{t}{gap}{fence}");
                now.w.plain += &t;
            },
            Event::SoftBreak => now.text(" "),
            Event::HardBreak => now.text(" "),
            Event::InlineHtml(t) if t.starts_with("<br") => now.text(" "),
            Event::TaskListMarker(on) => mark = Some(if on { "✓" } else { "○" }.into()),
            Event::Rule => { flush(&mut now, &mut out, &lists, &mut mark, quote); out.push(Block::Rule) }
            _ => {}
        }
    }
    flush(&mut now, &mut out, &lists, &mut mark, quote);
    out
}

/// A table's rows, with each column as wide as what's in it needs, and none so narrow that its words break up.
fn rows(t: Vec<(Vec<Words>, Option<PathBuf>)>, out: &mut Vec<Block>) {
    let n = t.iter().map(|r| r.0.len()).max().unwrap_or(0);
    if n == 0 { return }
    let len = |w: &Words| w.plain.chars().count() as f32;
    let mut wide: Vec<(f32, f32)> = (0..n).map(|c| {
        let all: Vec<f32> = t.iter().filter_map(|r| r.0.get(c)).map(len).collect();
        let most = all.iter().copied().fold(0., f32::max);
        let word = t.iter().filter_map(|r| r.0.get(c)).flat_map(|w| w.plain.split_whitespace()).map(|w| w.chars().count()).max().unwrap_or(1) as f32;
        // Between its usual cell and its longest one: a long tale in one cell shouldn't starve the rest.
        let share = ((all.iter().sum::<f32>() / all.len().max(1) as f32 + most) / 2.).clamp(word.clamp(3., 16.), 62.) + 3.;
        // A column of prices or dates has just the room it needs, so none is cut in two and the others get the rest. With many
        // columns there isn't room to promise that.
        // A filename needs its unbroken width even when most entries in this column are short.
        // Cap the reservation for an exceptionally long path. The view scales it to fit the row.
        let file = t.iter().filter_map(|r| r.0.get(c)).flat_map(|w| w.plain.split_whitespace())
            .filter(|w| w.contains(['/', '\\']) || w.rsplit_once('.').is_some_and(|(stem, ext)|
                !stem.is_empty() && ext.len() <= 12 && ext.chars().any(char::is_alphabetic)))
            .map(|w| w.chars().count()).max().unwrap_or(0) as f32;
        (share, if most <= 10. { word.min(80. / n as f32) } else { file.min(64.) })
    }).collect();
    if wide.iter().any(|w| w.1 == 0.) { wide.iter_mut().filter(|w| w.1 > 0. && w.1 <= 10.).for_each(|w| w.0 = 0.) }
    let sum: f32 = wide.iter().map(|w| w.0).sum();
    wide.iter_mut().for_each(|w| w.0 /= sum);
    let wide: std::sync::Arc<[(f32, f32)]> = wide.into();
    let pictured = t.iter().any(|r| r.1.is_some());
    for (i, (mut cells, picture)) in t.into_iter().enumerate() {
        cells.resize_with(n, Words::default);
        out.push(Block::Row { cells, head: i == 0, wide: wide.clone(), picture, pictured });
    }
}

/// Places that say what was searched for: the heading above, and the words.
pub fn passages(b: &[Block], words: &[String], most: usize) -> Vec<(String, String)> {
    let (mut head, mut v) = (String::new(), vec![]);
    for b in b {
        if let Block::Head(_, w) = b { head = w.plain.clone(); continue }
        let s = b.plain();
        let Some(at) = words.iter().filter_map(|w| super::find::next(&s, w, 0)).min() else { continue };
        v.push((head.clone(), super::find::around(&s, at, 90, 240)));
        if v.len() == most { break }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_filename_has_room_even_among_short_rows() {
        let name = "harbour_observations_in_september_2026.csv";
        let table = cut(&format!("|File|Notes|Date|\n|---|---|---|\n|{name}|A much longer explanation about the file.|12 Oct|\n|a|b|c|"));
        assert_eq!(table.len(), 3);
        for row in &table {
            let Block::Row { wide, .. } = row else { panic!() };
            assert_eq!(wide[0].1, name.len() as f32);
            assert_eq!(wide[1].1, 0.);
            assert!(wide[2].1 > 0.);
        }
        assert!(table[1].plain().contains(name));
    }

    fn cut(s: &str) -> Vec<Block> { markdown(s, Path::new("C:/none/a.md")) }

    /// A picture shows once somebody has looked at that exact one. Anything else has the same words in its place, with no name.
    #[test]
    fn only_a_picture_somebody_looked_at_shows() {
        let top = std::env::temp_dir().join(format!("pc-map-pictures-{}", std::process::id()));
        std::fs::create_dir_all(top.join("other")).unwrap();
        for f in ["seen.png", "secret-name.png", "other/seen-too.png"] { std::fs::write(top.join(f), f).unwrap() }
        let file = top.join("report.md");
        let of = |s: &str| {
            let b = markdown(s, &file);
            let n = b.iter().filter(|b| matches!(b, Block::Picture(..) | Block::Row { picture: Some(_), .. })).count();
            let say: String = b.iter().map(|b| match b { Block::Para(w) => w.plain.clone(), Block::Row { cells, .. } => cells.iter().map(|c| c.plain.clone()).collect::<Vec<_>>().join("|"), _ => String::new() }).collect();
            assert!(!say.contains("secret"), "{s}: {say}");
            (n, say.matches(HELD).count(), super::super::shelf::first_picture(s, &file).is_some())
        };
        let (seen, held) = ((1, 0, true), (0, 1, false));
        let ways = |f: &str| [format!("![secret]({f})"), format!("[secret]({f})"), format!("Words ![secret]({f}) more"), format!("| A | B |\n|---|---|\n| x | ![secret]({f}) |")];
        // With no table in the file, and with an empty one, there's none.
        for s in ways("seen.png") { assert_eq!(of(&s), held, "no table: {s}") }
        super::super::data::looked_at(Default::default());
        for s in ways("seen.png") { assert_eq!(of(&s), held, "an empty table: {s}") }
        super::super::data::looked_at(["seen.png", "other/seen-too.png"].iter().map(|f| super::super::data::sha(&top.join(f)).unwrap()).collect());
        for f in ["seen.png", "other/../SEEN.png", "other/seen-too.png"] { for s in ways(f) { assert_eq!(of(&s), seen, "{s}") } }
        for f in ["secret-name.png", "nowhere-secret.png", "//server/share/secret.png"] { for s in ways(f) { assert_eq!(of(&s), held, "{s}") } }
        // One inside the report itself, or on the web, is never drawn or fetched.
        for s in ["![secret](data:image/png;base64,c2Vlbi5wbmc=)", "![secret](https://e.com/secret.png)"] { assert_eq!(of(s), held, "{s}") }
        // Its bytes change after somebody looked: same name, and then even the same size and date.
        let (p, date) = (top.join("seen.png"), std::fs::metadata(top.join("seen.png")).unwrap().modified().unwrap());
        std::fs::write(&p, "another picture").unwrap();
        for s in ways("seen.png") { assert_eq!(of(&s), held, "changed: {s}") }
        assert!(!super::super::data::picture_as_checked(&p));
        std::fs::write(&p, "seen.pnG").unwrap();
        std::fs::File::options().write(true).open(&p).unwrap().set_modified(date).unwrap();
        assert!(!super::super::data::picture_as_checked(&p), "what's drawn is read again, whatever its date");
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn words_that_look_like_markup_stay_words() {
        for s in ["1. not a list", "# not a heading", "- a dash", "a_b*c [x] <y> & `z` \\", "=== 5) x", "2) two"] {
            let t = slint::StyledText::from_markdown(&safe(s)).unwrap_or_else(|e| panic!("{s}: {e}"));
            assert_eq!(t, slint::StyledText::from_plain_text(s), "{s}");
        }
    }
    #[test]
    fn every_part_is_there_in_order() {
        let b = cut("---\nname: x\n---\n# Top\n\nOne **bold** and `co_de` and [a link](https://e.com/a_b).\n\n- first\n  - under\n- [x] done\n\n3. three\n4. four\n\n> said\n\n```\nlet a = 1;\n```\n\n| A | B |\n|---|---|\n| 1 | two |\n\n---\n");
        let kinds: Vec<&str> = b.iter().map(|b| match b { Block::Head(..) => "head", Block::Para(_) => "para", Block::Item(..) => "item", Block::Quote(_) => "quote", Block::Code(_) => "code", Block::Row { .. } => "row", Block::Picture(..) => "picture", Block::Rule => "rule" }).collect();
        assert_eq!(kinds, ["head", "para", "item", "item", "item", "item", "item", "quote", "code", "row", "row", "rule"]);
        let marks: Vec<(u8, &str)> = b.iter().filter_map(|b| if let Block::Item(l, m, _) = b { Some((*l, m.as_str())) } else { None }).collect();
        assert_eq!(marks, [(0, "•"), (1, "•"), (0, "✓"), (0, "3."), (0, "4.")]);
        for b in &b { if let Block::Para(w) = b { assert_eq!(w.plain, "One bold and co_de and a link."); assert!(slint::StyledText::from_markdown(&w.md).is_ok()) } }
    }
    #[test]
    fn a_links_place_is_worked_out_from_its_file() {
        let f = Path::new("C:/a/b/c.md");
        assert_eq!(local(f, "../x%20y.png").unwrap(), PathBuf::from("C:/a/x y.png"));
        assert_eq!(local(f, "https://e.com/x.png"), None);
        assert_eq!(local(f, "#part"), None);
        for u in ["https://e.com/x", "http://a.b-c.org:8080/", "https://user@example.co.uk?x"] { assert!(on_the_web(u), "{u}") }
        for u in ["http://localhost/", "http://LOCALHOST:3773/x", "https://a.localhost", "http://localhost./", "http://127.0.0.1:80", "http://2130706433/", "http://0x7f.1/", "http://[::1]/", "http://e.com@localhost/", "http://localhost\\@e.com/", "http://%6cocalhost/", "http://pc/", "http://pc.local/", "http:///e.com", "file:///C:/a.md", "http://"] { assert!(!on_the_web(u), "{u}") }
    }
}
