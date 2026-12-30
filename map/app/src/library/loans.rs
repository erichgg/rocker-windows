//! Read-only activity for explicitly selected compatible catalogues.
use super::db::{Db, Put};
use super::{Library, Lines, Page, Rows, data, day, number};
use crate::{Day, Who};
use std::collections::HashMap;
use slint::{ModelRc, SharedString};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::SystemTime;

const PAGE: &str = "SELECT s.report,s.at,s.tool,COALESCE(t.title,'A chat, title not read yet') AS name,
    CASE WHEN t.title!='A private chat' AND t.title NOT LIKE 'A chat, title not read yet%' AND s.chat LIKE 'chat:%' THEN s.chat ELSE '' END AS thread,s.chat
FROM shown s JOIN k.pieces p ON p.id=s.report
LEFT JOIN (SELECT tool,chat,CASE WHEN max(chat_title='A private chat') THEN 'A private chat' ELSE max(chat_title) END AS title
    FROM k.uses WHERE chat!='' AND chat_title!='' GROUP BY tool,chat) t ON t.chat=s.chat AND t.tool=s.tool
WHERE p.private=0 AND (SELECT private_ready FROM k.about)=1 ORDER BY s.at DESC,s.report";
const PAGE_PRIVATE: &str = "SELECT count(*) FROM shown s JOIN k.pieces p ON p.id=s.report
WHERE p.private!=0 AND (SELECT private_ready FROM k.about)=1";

const NONE: &str = "There’s no record yet of who opened what.";
const BROKEN: &str = "The record of opens can’t be read right now, so who opened what isn’t known.";
/// The Library's file changed between its own read and this one, so the two may not agree on what's private or still there.
const MOVED: &str = "The Library just changed, so who opened what is being read again.";
const LATE: &str = "The last scan of the chats failed, so the newest opens are missing.";

pub struct Open { pub at: i64, pub tool: String, pub name: String, pub thread: String, pub chat: String }

#[derive(Default)]
pub struct Log {
    /// Why there's nothing to go by, in words. With this set, no count or name from here means anything.
    pub trouble: &'static str,
    /// The last scan failed, so what's here can be missing the newest.
    pub late: bool,
    /// When counting began.
    pub since: i64,
    /// Opens of private reports, which are only ever a number.
    pub private: i64,
    /// The newest first, by report.
    pub by: HashMap<i64, Vec<Open>>,
}

/// The log, what waits to go into it, and the mark a failed scan leaves.
pub type Stamp = [Option<(SystemTime, u64)>; 3];
fn beside(end: &str) -> PathBuf { data::file().with_file_name(format!("loans.db{end}")) }
pub fn stamp() -> Stamp {
    if data::local() { return [None; 3] }
    // An empty one says nothing: opening the log to read makes a new one.
    ["", "-wal", "-health"].map(|e| std::fs::metadata(beside(e)).ok().and_then(|m| Some((m.modified().ok()?, m.len()))).filter(|m| e != "-wal" || m.1 > 0))
}

/// The log for what was just read from the Library's file, whose stamp was `was` before that.
pub fn after(was: Option<data::Stamp>) -> Log {
    let log = read();
    if data::stamp() == was { log } else { Log { trouble: MOVED, late: log.late, ..Default::default() } }
}

pub fn read() -> Log {
    let mut log = match std::fs::metadata(beside("")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Log { trouble: NONE, ..Default::default() },
        Ok(m) if m.len() == 0 => Log { trouble: NONE, ..Default::default() },
        _ => ask().unwrap_or_else(|e| Log { trouble: if e.starts_with("no such table: shown") { NONE } else { BROKEN }, ..Default::default() }),
    };
    log.late = beside("-health").try_exists().unwrap_or(true);
    log
}

fn ask() -> Result<Log, String> {
    let db = Db::open(&beside(""))?;
    // It takes after the first, so it's read only too.
    db.each("attach ?1 as k", &[Put::S(&data::file().to_string_lossy())], |_| {})?;
    db.each("begin", &[], |_| {})?;
    let mut log = Log { trouble: NONE, ..Default::default() };
    db.each("select since from shown_about", &[], |r| (log.since, log.trouble) = (r.n(0), ""))?;
    if !log.trouble.is_empty() { return Ok(log) }
    db.each(PAGE, &[], |r| log.by.entry(r.n(0)).or_default().push(Open { at: r.n(1), tool: r.s(2).into(), name: r.s(3).trim().into(), thread: r.s(4).into(), chat: r.s(5).into() }))?;
    db.each(PAGE_PRIVATE, &[], |r| log.private = r.n(0))?;
    Ok(log)
}

/// What a row or a line says of who opened it. A hidden one is private, and has no app, time, or way in.
pub struct Opener<'a> { pub name: &'a str, pub tool: &'a str, pub thread: &'a str, pub hidden: bool }

impl Log {
    /// It may only have been busy, so it's worth another try though nothing changed.
    pub fn again(&self) -> bool { self.trouble == BROKEN }
    /// What's wrong with the record, in words, or nothing.
    fn wrong(&self) -> String {
        match (self.late, self.trouble) {
            (false, t) => t.into(),
            (true, "") => LATE.into(),
            (true, t) => format!("The last scan of the chats failed. {t}"),
        }
    }
    /// The opens of a report from `from` on.
    pub fn of(&self, report: i64, from: i64) -> &[Open] {
        let v = self.by.get(&report).map_or(&[][..], Vec::as_slice);
        &v[..v.partition_point(|o| o.at >= from)]
    }
    /// The Library's word on a chat comes with the log. `names` has the map's word too, so it settles it. A name that isn't
    /// in there at all can't be confirmed, so it isn't shown either.
    pub fn who<'a>(o: &'a Open, names: &HashMap<String, String>) -> Opener<'a> {
        if o.name == data::HIDDEN || names.get(&o.chat).map_or(!o.name.starts_with(data::UNREAD), |n| n == data::HIDDEN) {
            return Opener { name: data::HIDDEN, tool: "", thread: "", hidden: true }
        }
        Opener { name: &o.name, tool: &o.tool, thread: if data::named(names, &o.thread).is_some() { &o.thread } else { "" }, hidden: false }
    }
}

/// "Today, 11:01".
pub fn when(at: i64, now: i64) -> String {
    let mut d = day(at, now);
    if let Some(c) = d.get_mut(..1) { c.make_ascii_uppercase() }
    format!("{d}, {}", crate::load::clock(at))
}

/// How the reports are listed: opened, loaded when a chat started, and not opened. The fourth, 3, is loaded and not opened.
pub const OPENED: i32 = 0;
pub const STARTS: i32 = 1;
pub const UNOPENED: i32 = 2;
/// Beside the list, a report has at most this many chats, the newest ones.
const CHATS: usize = 30;

/// One row's words, beside the report's own.
#[derive(Clone, Default, PartialEq)]
pub struct Opened { pub count: String, pub by: String, pub tool: String, pub hidden: bool, pub when: String }

impl Library {
    /// Which of the Library's own spans is picked. Its longest is all of its records.
    fn opens_span(&self) -> usize { 2 - self.here.within.min(2) }
    /// The start of the time that's picked.
    fn opens_from(&self) -> i64 {
        let b = &self.desk.books;
        match self.here.within { 0 if self.here.open_tab != OPENED && b.from > 0 => b.from, w => data::midnight(self.desk.now, [13, 6, 0][w.min(2)]) }
    }

    /// Whether a report belongs under the tab that's open. With no log, nobody can say what was opened or wasn't.
    pub(super) fn opens_has(&self, q: &data::Piece) -> bool {
        let (log, from) = (&self.log, self.opens_from());
        let loaded = q.used().starts[self.opens_span()] > 0;
        if self.here.open_tab == STARTS { return loaded }
        if !log.trouble.is_empty() { return false }
        match self.here.open_tab {
            OPENED => !log.of(q.id, from).is_empty(),
            UNOPENED => !q.gone && log.of(q.id, 0).is_empty(),
            _ => loaded && log.of(q.id, from).is_empty(),
        }
    }

    /// Puts them in the order that's picked, and says what each row says.
    fn opens_rows(&self, ids: &mut [u32]) -> Vec<Opened> {
        let (d, h, log, span) = (&self.desk, &self.here, &self.log, self.opens_span());
        let from = self.opens_from();
        let last = |i: &u32| log.of(d.piece(*i).id, 0).first().map_or(0, |o| o.at);
        let main = |i: &u32| match h.open_tab { OPENED => log.of(d.piece(*i).id, from).len() as u32, UNOPENED => 0, _ => d.piece(*i).used().starts[span] };
        // A tab with no opens has no order by them.
        match if h.open_tab == UNOPENED && h.sort > 0 { 2 } else { h.sort } {
            1 => ids.sort_by_key(|i| std::cmp::Reverse(last(i))),
            2 => ids.sort_by_cached_key(|i| d.piece(*i).title.to_lowercase()),
            // They came in newest first, and that settles a tie.
            _ => ids.sort_by_key(|i| std::cmp::Reverse((main(i), if h.open_tab == OPENED { last(i) } else { 0 }))),
        }
        let plus = if d.books.counted { "" } else { "+" };
        ids.iter().map(|i| {
            let q = d.piece(*i);
            let newest = log.of(q.id, 0).first();
            let mut o = Opened { when: newest.map_or(if log.trouble.is_empty() { "None" } else { "Not known" }.into(), |o| when(o.at, d.now)), ..Default::default() };
            match h.open_tab {
                OPENED => if let Some(n) = newest {
                    let w = Log::who(n, &self.names);
                    (o.by, o.tool, o.hidden) = (w.name.into(), w.tool.into(), w.hidden);
                    o.count = number(main(i) as i64);
                },
                UNOPENED => o.count = "No record".into(),
                _ => o.count = format!("{}{plus} of {}", number(main(i) as i64), number(d.books.starts[span] as i64)),
            }
            o
        }).collect()
    }

    /// The line under the tabs: what's listed, and what may be missing from it.
    fn opens_note(&self) -> String {
        let (log, tab) = (&self.log, self.here.open_tab);
        if tab == STARTS { return format!("Put in front of a chat when it starts. Loading isn’t reading. {}", log.wrong()).trim_end().into() }
        if !log.trouble.is_empty() { return log.wrong() }
        let began = super::moment(log.since);
        let mut s = match tab {
            OPENED => "These are the opens we can confirm. Some may be missing. An open doesn’t tell us what the chat did with it.".to_owned(),
            UNOPENED => format!("No open on record since {began}. Some may be missing."),
            _ => "Put in front of a chat when it starts, with no open on record. Some may be missing.".into(),
        };
        if tab != UNOPENED && log.since > self.opens_from() { s += &format!(" Counting began {began}.") }
        if log.late { s += " "; s += LATE }
        if tab == OPENED && log.private > 0 { s += &format!(" Private reports were opened {} in all.", super::times(log.private as u32)) }
        s
    }

    /// Usage, for reports: the list, its tabs, and what they say.
    pub(super) fn opens(&mut self, p: &Page, mut ids: Vec<u32>) {
        let (d, h) = (self.desk.clone(), self.here.clone());
        let rows = self.opens_rows(&mut ids);
        if self.at().is_none_or(|i| !ids.contains(&i)) { self.here.picked = ids.first().map(|i| d.piece(*i).id) }
        p.set_span(h.span as i32);
        p.set_used_tab(h.used_tab);
        p.set_used_sort(h.used_sort);
        p.set_open_tab(h.open_tab);
        p.set_list_name("Usage".into());
        p.set_list_count(number(ids.len() as i64).into());
        p.set_list_note(self.opens_note().into());
        let silent = !self.log.trouble.is_empty() && h.open_tab != STARTS;
        p.set_list_empty(if silent { "".into() } else if h.typed.trim().is_empty() { "No report here matches what’s picked.".into() } else if self.found.done { slint::format!("No report here has “{}” in it.", h.typed.trim()) } else { "Looking".into() });
        let first = match h.open_tab { OPENED => "Most opened", UNOPENED => "Newest", _ => "Most loaded" };
        let sorts: Vec<SharedString> = if h.open_tab == UNOPENED { vec![first.into(), "Name".into()] } else { vec![first.into(), "Last opened".into(), "Name".into()] };
        super::put(p.get_opens_sorts(), sorts, |v| p.set_opens_sorts(v));
        let longest = if h.open_tab == OPENED || d.books.from <= 0 { "Last 14 days".into() } else { slint::format!("Since {}", day(d.books.from, d.now)) };
        super::put(p.get_periods(), vec!["Today".into(), "Last 7 days".into(), longest], |v| p.set_periods(v));
        // What was never opened has no time to pick.
        p.set_period(if h.open_tab == UNOPENED { -1 } else { self.opens_span() as i32 });
        // The same rows stay as they are, so nothing blinks when something else on the page changes.
        let words = &self.found.words;
        if !self.lines.as_ref().is_some_and(|l| l.ids == ids && Rc::ptr_eq(&l.desk, &d) && matches!(&l.rows, Rows::Opened(r, w) if *r == rows && w == words)) {
            let l = Rc::new(Lines::new(d.clone(), ids.clone(), Rows::Opened(rows, words.clone())));
            self.lines = Some(l.clone());
            p.set_list(ModelRc::from(l));
        }
        p.set_row(self.at().and_then(|i| ids.iter().position(|k| *k == i)).map_or(-1, |r| r as i32));
        self.ids = ids;
    }

    /// The chart and the chats beside the list, for the report that's picked. They're always about two weeks.
    pub(super) fn opens_detail(&self, p: &Page) {
        let Some(i) = self.at() else { return };
        let d = &self.desk;
        let (q, now, log) = (d.piece(i), d.now, &self.log);
        let starts: Vec<i64> = (0..14).rev().map(|n| data::midnight(now, n)).collect();
        let opens = log.of(q.id, starts[0]);
        let mut seen = std::collections::HashSet::new();
        // A chat has one line, for its newest open. Private ones share theirs, so not even how many there are shows.
        let mut who: Vec<Who> = opens.iter().filter_map(|o| {
            let w = Log::who(o, &self.names);
            if !seen.insert((w.thread, w.name, w.tool)) { return None }
            Some(Who { name: w.name.into(), chat: w.thread.into(), note: if w.hidden { "".into() } else { slint::format!("{} · {}", w.tool, when(o.at, now)) }, sure: !w.hidden, ..Default::default() })
        }).collect();
        let more = who.len().saturating_sub(CHATS);
        who.truncate(CHATS);
        super::put(p.get_openers(), who, |v| p.set_openers(v));
        p.set_openers_more(if more > 0 { slint::format!("And {} that opened it earlier.", super::many(more as i64, "chat", "chats")) } else { "".into() });
        let mut days = [0; 14];
        for o in opens { days[starts.partition_point(|t| *t <= o.at) - 1] += 1 }
        let most = days.iter().copied().max().unwrap_or(0).max(1) as f32;
        super::put(p.get_open_days(), if opens.is_empty() { vec![] } else { starts.iter().zip(days).map(|(t, n)| Day { name: day(*t, now).into(), a: n as f32 / most, n, ..Default::default() }).collect() }, |v| p.set_open_days(v));
        super::put(p.get_open_labels(), if opens.is_empty() { vec![] } else { vec![day(starts[0], now).into(), day(starts[6], now).into(), "Today".into()] }, |v| p.set_open_labels(v));
        p.set_open_count(if opens.is_empty() { "".into() } else { number(opens.len() as i64).into() });
        p.set_open_noun(if opens.len() == 1 { "confirmed open" } else { "confirmed opens" }.into());
        let began = super::moment(log.since);
        let last = log.of(q.id, 0).first();
        p.set_open_head(if log.trouble.is_empty() && last.is_none() { "Not opened" } else { "Activity" }.into());
        p.set_open_last(match last {
            _ if !log.trouble.is_empty() => log.wrong().into(),
            None => slint::format!("There’s no open on record since {began}. {}", if log.late { LATE } else { "Some may be missing." }),
            // A day before counting began isn't a day it wasn't opened.
            Some(o) => slint::format!("Last opened {} at {}.{}", day(o.at, now), crate::load::clock(o.at), if log.late { format!(" {LATE}") } else if log.since > starts[0] { format!(" Counting began {began}.") } else { String::new() }),
        });
    }
}
