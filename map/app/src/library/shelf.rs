//! What the pages are given, made only for the rows that show: a piece's line, a report's part, and its pictures.

use super::data::{Books, KINDS, Piece};
use super::find;
use super::page::{Block, Words};
use crate::{Bit, Book, Cell, Part};
use slint::{Color, Image, Model, ModelNotify, ModelRc, ModelTracker, SharedString, StyledText, VecModel};
use std::cell::{Cell as Slot, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};

/// A project's tile: its letter, its colour, and its logo's place in the list, or -1.
#[derive(Clone)]
pub struct Tile { pub letter: SharedString, pub tint: Color, pub logo: i32 }

/// What every row is made from. Nothing in it changes, so a row can be made at any time.
pub struct Desk { pub books: Arc<Books>, pub tiles: Vec<Tile>, pub now: i64 }

pub fn list<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> { ModelRc::new(VecModel::from(v)) }
fn bits(v: Vec<(String, bool)>) -> ModelRc<Bit> { list(v.into_iter().map(|(t, m)| Bit { t: t.into(), m }).collect()) }

/// Today, yesterday, or the day.
pub fn day(t: i64, now: i64) -> String {
    use chrono::{Datelike, Local, TimeZone};
    let at = |t: i64| Local.timestamp_opt(t, 0).single().map(|t| t.date_naive());
    let (Some(d), Some(n)) = (at(t).filter(|_| t > 0), at(now)) else { return String::new() };
    match n.num_days_from_ce() - d.num_days_from_ce() {
        0 => "today".into(),
        1 => "yesterday".into(),
        _ if d.year() == n.year() => d.format("%-d %b").to_string(),
        _ => d.format("%-d %b %Y").to_string(),
    }
}
/// The same with the time, for where the records start.
pub fn moment(t: i64) -> String {
    use chrono::{Local, TimeZone};
    Local.timestamp_opt(t, 0).single().map(|t| t.format("%-d %b, %H:%M").to_string()).unwrap_or_default()
}
/// "2 h ago", or the day.
pub fn since(t: i64, now: i64) -> String {
    match crate::load::ago(t, now) { s if s.ends_with(" min") || s.ends_with(" h") => format!("{s} ago"), s if s == "now" => "just now".into(), s => s }
}
pub fn many(n: impl Into<i64>, one: &str, more: &str) -> String { let n = n.into(); format!("{} {}", number(n), if n == 1 { one } else { more }) }
pub fn number(n: i64) -> String {
    let s = n.abs().to_string();
    let v: Vec<&str> = s.as_bytes().rchunks(3).rev().map(|c| std::str::from_utf8(c).unwrap()).collect();
    format!("{}{}", if n < 0 { "-" } else { "" }, v.join(","))
}

/// How often, in one short line, for a piece that says nothing else.
pub fn used(u: &super::data::Tally, counted: bool) -> String {
    if u.total > 0 { return format!("Used {}{}", if counted { "" } else { "at least " }, many(u.total, "time", "times")) }
    let v: Vec<String> = [(0, "opened"), (4, "run"), (1, "in a search"), (3, "loaded at a start")].iter().filter(|(k, _)| u.n[*k][2] > 0).map(|(k, s)| format!("{s} {}{}", if counted { "" } else { "at least " }, many(u.n[*k][2] as i64, "time", "times"))).collect();
    let mut s = if v.is_empty() { "no use on record".into() } else { v.join(", ") };
    if let Some(c) = s.get_mut(..1) { c.make_ascii_uppercase() }
    s
}

fn display_title(s: &str) -> SharedString {
    if s.trim().is_empty() {
        return "Untitled".into();
    }
    if let Some(name) = s.strip_suffix(".md").filter(|n| n.contains('_')) {
        let mut clean = name.replace('_', " ");
        if let Some(first) = clean.get_mut(..1) { first.make_ascii_uppercase() }
        clean.into()
    } else { s.into() }
}

const KIND_LABELS: [&str; 7] = ["Report", "Rule", "Memory", "Skill", "Tool", "Project page", "Decision"];
const KIND_ICONS: [&str; 7] = ["file-text", "scale", "notebook-pen", "shapes", "square-terminal", "folder-closed", "circle-check"];

impl Desk {
    pub fn piece(&self, i: u32) -> &Piece { &self.books.pieces[i as usize] }
    pub fn project(&self, p: &Piece) -> SharedString { let s = &self.books.projects[p.project as usize]; if s.is_empty() { "No project".into() } else { s.as_str().into() } }

    pub fn book(&self, i: u32, span: usize) -> Book {
        let p = self.piece(i);
        let t = &self.tiles[p.project as usize];
        let tag = if p.private { "Private" } else if p.gone { "Gone" } else if p.hidden() { "Name only" } else if p.aside { "Archived" } else { "" };
        let local=self.books.local.is_some();
        let kind_icon = if local { ["file-text","notebook-pen","code-xml"][p.kind] } else if p.private || p.hidden() { "lock-keyhole" } else if p.gone { "file-question" } else { KIND_ICONS[p.kind] };
        Book {
            n: i as i32, title: display_title(&p.title), kind: (if local {super::scan::LABELS[p.kind]} else {KINDS[p.kind].2}).into(), kind_label: (if local {super::scan::LABELS[p.kind]} else {KIND_LABELS[p.kind]}).into(), kind_icon: kind_icon.into(), kind_index: p.kind as i32, copies: p.copies as i32, tag: tag.into(), subject: self.books.subjects[p.subject as usize].as_str().into(), project: self.project(p),
            answer: if p.private { "".into() } else { p.answer.as_str().into() }, letter: t.letter.clone(), tint: t.tint, logo: t.logo, when: day(p.date(), self.now).into(), private: p.private, gone: p.gone,
            in_use: p.finds[0] as i32, decide: p.finds[1] as i32, waiting: p.finds[2] as i32, down: p.finds[3] as i32,
            opened: p.used().n[0][span] as i32, found: p.used().n[1][span] as i32, shown: p.used().n[2][span] as i32, loaded: p.used().n[3][span] as i32, ran: p.used().n[4][span] as i32,
            chats: p.used().chats[span] as i32, last: crate::load::ago(p.used().meant_last(), self.now).into(), least: p.least,
            runs: match (p.used().n[4][span], p.least) { (0, true) => "not known".into(), (n, least) if n > 0 && (least || !self.books.counted) => slint::format!("{}+", number(n as i64)), (n, _) => number(n as i64).into() }, ..Default::default()
        }
    }

    /// A row of a list, with his words marked where they are.
    fn row(&self, i: u32, words: &[String], inside: Option<&str>) -> Book {
        let mut b = self.book(i, 2);
        let p = self.piece(i);
        if !p.private && p.date()>=super::data::midnight(self.now,0) { b.when=crate::load::clock(p.date()).into() } else if b.when=="yesterday" { b.when="Yesterday".into() }
        let say = if p.gone { "The file isn't there any more.".into() } else if p.private { used(p.used(), self.books.counted) } else if let Some(line) = inside.filter(|s| !s.is_empty()) {
            line.to_owned()
        } else if !words.is_empty() && !p.answer.is_empty() && words.iter().any(|w| p.answer.to_lowercase().contains(&w.to_lowercase())) {
            p.answer.clone()
        } else {
            String::new()
        };
        if !words.is_empty() { b.bits = bits(find::cut(&b.title, words)) }
        if !say.is_empty() { b.say = bits(find::cut(&say, words)) }
        b
    }
}

/// What a list of rows is for.
#[derive(Clone)]
pub enum Rows {
    /// Found, or picked at the side.
    Plain(Vec<String>, u32),
    /// Used by one chat: how, in words.
    Chat(Vec<SharedString>),
    /// Used most, with bars against the most opened one.
    Used(usize, u32),
    /// Loaded when chats start, out of this many.
    Starts(usize, u32),
    Never,
    /// The reports in Usage: what each row says of its opens, and his words.
    Opened(Vec<super::loans::Opened>, Vec<String>),
}
pub struct Lines { pub duplicates: HashMap<u32, usize>, pub desk: Rc<Desk>, pub ids: Vec<u32>, pub rows: Rows, pub inside: Inside }
impl Lines {
    pub fn new(desk: Rc<Desk>, ids: Vec<u32>, rows: Rows) -> Lines {
        let mut duplicates = HashMap::new();
        if matches!(&rows, Rows::Plain(words, _) if !words.is_empty()) {
            let mut names: HashMap<&str, (u32, usize)> = HashMap::new();
            for &i in &ids {
                let (first, count) = names.entry(&desk.piece(i).title).or_insert((i, 0));
                *count += 1;
                if *count > 1 {
                    duplicates.insert(*first, 1);
                    duplicates.insert(i, *count);
                }
            }
        }
        Lines { desk, ids, rows, duplicates, inside: Default::default() }
    }
}
/// The line from inside each piece that has his words, read when its row shows.
#[derive(Default)]
pub struct Inside { said: RefCell<HashMap<u32, Option<String>>>, ask: Option<Sender<Ask>>, notify: ModelNotify }
/// A row's line to find: the search it's for, its row and piece, the file, and the words.
pub struct Ask { pub search: u32, pub row: usize, pub piece: u32, pub path: PathBuf, pub sha: String, pub title: String, pub words: Vec<String> }
impl Inside {
    pub fn new(ask: Sender<Ask>) -> Inside { Inside { ask: Some(ask), ..Default::default() } }
    pub fn arrive(&self, row: usize, piece: u32, s: String) { self.said.borrow_mut().insert(piece, Some(s)); self.notify.row_changed(row) }
}
impl Model for Lines {
    type Data = Book;
    fn row_count(&self) -> usize { self.ids.len() }
    fn row_data(&self, n: usize) -> Option<Book> {
        let i = *self.ids.get(n)?;
        Some(match &self.rows {
            Rows::Plain(w, search) => {
                let p = self.desk.piece(i);
                if let (Some(ask), false) = (&self.inside.ask, w.is_empty() || p.shut() || p.gone) {
                    if let std::collections::hash_map::Entry::Vacant(e) = self.inside.said.borrow_mut().entry(i) { e.insert(None); let _ = ask.send(Ask { search: *search, row: n, piece: i, path: (&p.path).into(), sha: p.sha.clone(), title: p.title.clone(), words: w.clone() }); }
                }
                let mut b = self.desk.row(i, w, self.inside.said.borrow().get(&i).and_then(|s| s.as_deref()));
                if let Some(n) = self.duplicates.get(&i) {
                    b.note = slint::format!("{} · {} #{n}", b.project, b.kind);
                }
                b
            }
            Rows::Chat(s) => { let mut b = self.desk.row(i, &[], None); b.say = list(vec![Bit { t: s[n].clone(), m: false }]); b }
            Rows::Used(span, most) => {
                let mut b = self.desk.book(i, *span);
                let u = self.desk.piece(i).used();
                b.last = if u.meant(*span) > 0 && u.meant_last() > 0 { moment(u.meant_last()).into() } else { "".into() };
                b.part = b.opened as f32 / (*most).max(1) as f32; b }
            Rows::Starts(span, all) => { let mut b = self.desk.book(i, *span); b.note = slint::format!("{}{} of {all} chats", if self.desk.books.counted { "" } else { "at least " }, self.desk.piece(i).used().starts[*span]); b }
            Rows::Never => self.desk.book(i, 2),
            Rows::Opened(v, words) => {
                let mut b = self.desk.row(i, words, None);
                let o = &v[n];
                (b.opens, b.by, b.by_tool, b.by_hidden, b.last) = (o.count.as_str().into(), o.by.as_str().into(), o.tool.as_str().into(), o.hidden, o.when.as_str().into());
                b
            }
        })
    }
    fn model_tracker(&self) -> &dyn ModelTracker { &self.inside.notify }
}

pub fn rich(w: &Words) -> StyledText { StyledText::from_markdown(&w.md).unwrap_or_else(|_| StyledText::from_plain_text(&w.plain)) }

/// The parts of the report that's open.
pub struct Parts { pub blocks: Rc<Vec<Block>>, pub from: usize, pub to: usize, pub pics: Rc<Pics> }
impl Model for Parts {
    type Data = Part;
    fn row_count(&self) -> usize { self.to - self.from }
    fn row_data(&self, n: usize) -> Option<Part> {
        let b = self.blocks.get(self.from + n).filter(|_| n < self.row_count())?;
        let mut p = Part { pic: -1, ..Default::default() };
        match b {
            Block::Head(l, w) => { (p.kind, p.level, p.plain) = (1, *l as i32, w.plain.as_str().into()) }
            Block::Para(w) => { (p.kind, p.words) = (2, rich(w)) }
            Block::Item(l, m, w) => { (p.kind, p.level, p.mark, p.words) = (3, *l as i32, m.as_str().into(), rich(w)) }
            Block::Quote(w) => { (p.kind, p.words) = (4, rich(w)) }
            Block::Code(s) => { (p.kind, p.plain) = (5, s.as_str().into()) }
            Block::Row { cells, head, wide, picture, pictured } => {
                (p.kind, p.head, p.pictured) = (6, *head, *pictured);
                p.minimum = wide.iter().map(|w| w.1).sum();
                p.cells = list(cells.iter().zip(wide.iter()).map(|(c, w)| Cell { words: rich(c), wide: w.0, least: w.1 }).collect());
                if let Some(f) = picture { p.pic = self.pics.of(f) }
            }
            Block::Picture(f, _) => {
                p.kind = 7;
                match self.pics.ratio(f) { Some(r) => (p.ratio, p.pic) = (r, self.pics.of(f)), None => p.plain = "This picture can't be shown.".into() }
            }
            Block::Rule => p.kind = 8,
        }
        Some(p)
    }
    fn model_tracker(&self) -> &dyn ModelTracker { &() }
}

/// Pictures, read when a row that has one shows, and let go when others need the room. Whatever is on the page keeps its own.
pub struct Pics {
    paths: RefCell<Vec<PathBuf>>,
    known: RefCell<HashMap<PathBuf, i32>>,
    ratios: RefCell<HashMap<PathBuf, f32>>,
    kept: RefCell<Vec<(usize, Image, usize)>>,
    asked: RefCell<std::collections::HashSet<usize>>,
    bad: RefCell<std::collections::HashSet<usize>>,
    ask: Sender<(u32, usize, PathBuf)>,
    generation: Slot<u32>,
    notify: ModelNotify,
    most: usize,
    pub loads: Slot<u32>,
}
impl Pics {
    /// `size` is the biggest it's read at, and `most` how many bytes are kept. `checked` is for all but the projects' own marks.
    pub fn new(size: (u32, u32), most: usize, checked: bool, tell: impl Fn(u32, usize, Option<(Vec<u8>, u32, u32)>) + Send + 'static) -> Rc<Pics> {
        let (ask, asks) = channel::<(u32, usize, PathBuf)>();
        std::thread::Builder::new().name("library pictures".into()).spawn(move || {
            crate::pictures::begin();
            // Checked again after it's read, so one that has changed since isn't drawn.
            for (generation,i,p) in asks {
                let got=if checked {
                    super::covers::approved(&p,size,std::time::Instant::now()+std::time::Duration::from_millis(1200))
                } else { crate::pictures::large(&p,size.0,size.1) };
                tell(generation,i,got);
            }
        }).expect("a thread");
        Rc::new(Pics { generation: Default::default(), paths: Default::default(), known: Default::default(), ratios: Default::default(), kept: Default::default(), asked: Default::default(), bad: Default::default(), ask, notify: Default::default(), most, loads: Slot::new(0) })
    }
    pub fn of(&self, p: &Path) -> i32 {
        if let Some(i) = self.known.borrow().get(p) { return *i }
        let i = { let mut v = self.paths.borrow_mut(); v.push(p.into()); v.len() as i32 - 1 };
        self.known.borrow_mut().insert(p.into(), i);
        self.notify.row_added(i as usize, 1);
        i
    }
    /// How wide it is against its height. It's measured with the report, off the window's thread. None if it can't be read.
    pub fn ratio(&self, p: &Path) -> Option<f32> { self.ratios.borrow().get(p).copied() }
    pub fn measured(&self, v: Vec<(PathBuf, f32)>) { self.ratios.borrow_mut().extend(v) }
    pub fn arrive(&self, generation:u32, i: usize, got: Option<(Vec<u8>, u32, u32)>) {
        if generation!=self.generation.get(){return}
        self.asked.borrow_mut().remove(&i);
        let Some((px, w, h)) = got else { self.bad.borrow_mut().insert(i); return };
        self.loads.set(self.loads.get() + 1);
        let mut k = self.kept.borrow_mut();
        k.push((i, Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(&px, w, h)), px.len()));
        while k.len() > 1 && k.iter().map(|p| p.2).sum::<usize>() > self.most { k.remove(0); }
        drop(k);
        self.notify.row_changed(i);
    }
    pub fn forget(&self) { self.kept.borrow_mut().clear() }
    /// Other pictures may show now, so each is read and checked again.
    pub fn again(&self) { self.generation.set(self.generation.get().wrapping_add(1)); self.asked.borrow_mut().clear(); self.forget(); self.bad.borrow_mut().clear(); self.notify.reset() }
}
impl Model for Pics {
    type Data = Image;
    fn row_count(&self) -> usize { self.paths.borrow().len() }
    fn row_data(&self, i: usize) -> Option<Image> {
        if i >= self.row_count() { return None }
        if let Some(p) = self.kept.borrow().iter().find(|p| p.0 == i) { return Some(p.1.clone()) }
        if !self.bad.borrow().contains(&i) && self.asked.borrow_mut().insert(i) { let _ = self.ask.send((self.generation.get(), i, self.paths.borrow()[i].clone())); }
        Some(Image::default())
    }
    fn model_tracker(&self) -> &dyn ModelTracker { &self.notify }
}

/// The first picture a report shows, if it's still there.
pub fn first_picture(text: &str, file: &Path) -> Option<PathBuf> {
    let mut at = 0;
    for _ in 0..40 {
        let i = at + text[at..].find("](")? + 2;
        let end = i + text[i..].find([')', '\n'])?;
        at = end;
        let l = text[i..end].trim_matches(['<', '>', ' ']);
        if l.rsplit_once('.').is_some_and(|(_, e)| crate::pictures::is(&e.to_ascii_lowercase())) { if let Some(p) = super::page::picture(file, l) { return Some(p) } }
    }
    None
}

/// The top of a report as small words, for a shelf's picture of it. A table's rows are read as words, without the row that
/// names its columns.
pub fn first_lines(text: &str) -> String {
    let body = text.strip_prefix("---").and_then(|r| r.split_once("\n---")).map_or(text, |x| x.1);
    let rule = |l: &str| l.contains('-') && l.trim().chars().all(|c| "|-: ".contains(c));
    let mut lines = body.lines().peekable();
    let mut top = vec![];
    while let Some(l) = lines.next() {
        let row = l.trim().strip_prefix('|');
        if row.is_some() && lines.peek().is_some_and(|n| n.contains('|') && rule(n)) { continue }
        let words = find::bare(&row.map_or(l.into(), |r| r.split('|').map(str::trim).filter(|c| !c.is_empty()).collect::<Vec<_>>().join(", ")));
        if !words.chars().any(char::is_alphanumeric) { continue }
        top.push(words.chars().take(200).collect::<String>());
        if top.len() == 9 { break }
    }
    top.join("\n")
}

#[cfg(test)]
mod tests {
    /// The small preview at a shelf's head has no bars from a table in it, and a report that's only a table still has one.
    #[test]
    fn a_table_reads_as_words() {
        let t = "# Masts\n\nThe short one.\n\n| # | What | Cost |\n|---|:---|---:|\n| 1 | **Oak** mast | 12.40 |\n| 2 | Pine mast | |\n\nMend first.\n";
        assert_eq!(super::first_lines(t), "Masts\nThe short one.\n1, Oak mast, 12.40\n2, Pine mast\nMend first.");
        assert_eq!(super::first_lines("| What |\n|---|\n| Oak |\n"), "Oak");
        assert_eq!(super::first_lines("---\ntitle: x\n---\nOne\n- two | three\n---\n"), "One\ntwo | three");
    }
}
