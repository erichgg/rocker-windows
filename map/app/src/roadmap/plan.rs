//! What the Roadmap says: which items a view holds, in what order, in which words, and where each one goes on the page.
//! It knows nothing of files or windows, so its tests need neither.
//!
//! Colors mean one thing each. Amber: it waits for the person at this PC, and only that. Blue: it starts by itself, and what's picked.
//! Red: it went wrong. Gray: it's somebody else's. A project has its color from the map.

use super::list::{self, Clock, Item, List, State, When};
use crate::{Ink, RoadCell, RoadChoice, RoadEvent, RoadGroup, RoadPart, RoadRow, RoadSizes, RoadView};
use chrono::{Datelike, Days, NaiveDate, NaiveTime, Timelike};
use slint::{Color, Image, SharedString};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The last isn't at the side. It opens from "About this list".
pub const VIEWS: [&str; 11] = ["Upcoming", "Next 7 days", "Needs somebody", "Starts by itself", "Waiting on you", "Missed", "Failed", "Waiting", "Needs a date", "Parked", "Switched off"];
const ICONS: [&str; 11] = ["layers", "calendar-days", "mouse-pointer-click", "clock-3", "circle-dot", "circle-alert", "ban", "timer", "file-question", "archive", "clock-3"];
pub const UPCOMING: usize = 0;
const NEXT: usize = 1;
const SOMEBODY: usize = 2;
const ITSELF: usize = 3;
pub const YOU: usize = 4;
pub const MISSED: usize = 5;
pub const FAILED: usize = 6;
const WAITING: usize = 7;
const NO_DATE: usize = 8;
pub const PARKED: usize = 9;
pub const OFF: usize = 10;
mod week;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scope { Mine, Team, All }
impl Scope {
    fn includes(self, p: &Plan) -> bool {
        match self { Self::Mine => p.personal, Self::Team => !p.personal || p.team_meeting, Self::All => true }
    }
}

pub const MONTH: usize = 0;
pub const WEEK: usize = 1;
pub const DAY: usize = 2;
pub const AGENDA: usize = 3;
pub const SORTS: [&str; 6] = ["Soonest", "Title", "Project", "Owner", "How it starts", "Latest"];
pub const SPANS: [&str; 5] = ["Any date", "Today", "Tomorrow", "Through Saturday", "After Saturday"];
pub const WORK: [&str; 5] = ["Any item", "Somebody has to do this", "Starts by itself", "Waiting for something", "Moved twice or more"];
pub const QUICK: [&str; 3] = ["Any item", "Waiting for something", "Moved twice or more"];
/// What a name that has to stay off the screen is called.
pub const PRIVATE: &str = "Private item";

/// Current view, restored by Back.
#[derive(Clone, PartialEq, Debug)]
pub struct Here {
    pub view: usize, pub query: String, pub narrow: String, pub by_owner: bool, pub pick: Vec<String>, pub order: usize, pub quick: usize, pub folded: bool,
    pub sort: usize, pub down: bool, pub span: usize, pub work: usize,
    pub scope: Scope, pub calendar: bool, pub range: usize, pub day: NaiveDate, pub open: Option<String>, pub parked: Option<String>, pub page: usize, pub hidden: bool,
}
impl Here {
    pub fn new(day: NaiveDate) -> Here { Here { view: UPCOMING, query: String::new(), narrow: String::new(), by_owner: false, pick: vec![], order: 0, quick: 0, folded: false, sort: 0, down: false, span: 0, work: 0, scope: Scope::Mine, calendar: true, range: WEEK, day, open: None, parked: None, page: 0, hidden: false } }
    pub fn narrowed(&self) -> bool { !self.query.trim().is_empty() || !self.pick.is_empty() || self.work > 0 || self.span > 0 }
    pub fn month(&self) -> NaiveDate { self.day.with_day(1).unwrap() }
}
/// These have no days to put on a calendar.
pub fn only_a_list(view: usize) -> bool { view >= WAITING || view == ITSELF }

/// What the map knows that the list doesn't: which chats it has, and each project's color and picture.
#[derive(Default)]
pub struct Map {
    /// Each chat on the map by its id, and whether the map keeps its name off its card.
    pub chats: HashMap<String, (u64, bool)>,
    /// The map isn't showing any names now, because it couldn't check what's private.
    pub held: bool,
    /// Until the map is current it cannot vouch for chats it hasn't seen.
    pub incomplete: bool,
    pub projects: HashMap<String, (Color, Option<Image>)>,
}
pub fn same(s: &str) -> String { s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect() }
impl Map {
    fn tint(&self, project: &str) -> Color {
        let k = same(project);
        if let Some(p) = self.projects.get(&k) { return p.0 }
        if k.is_empty() { return Color::from_rgb_u8(0x88, 0x88, 0x88) }
        let c = crate::look::lch(0.76, 0.14, [140., 330., 85., 185., 300., 20., 165., 110., 205.][crate::tree::key(&k) as usize % 9]);
        Color::from_rgb_u8(c[0], c[1], c[2])
    }
    fn logo(&self, project: &str) -> Image { self.projects.get(&same(project)).and_then(|p| p.1.clone()).unwrap_or_default() }
}
fn letter(s: &str) -> SharedString { s.chars().find(|c| c.is_alphanumeric()).map_or("?".into(), |c| c.to_uppercase().collect::<String>().into()) }

/// How much of an item can be shown. The cards' own rule: a private chat shows its name and nothing more, and one whose
/// name the map keeps to itself doesn't show that either.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shows { All, Name, Nothing }

/// One item, with everything about it worked out for this minute.
#[derive(Clone, Debug)]
pub struct Plan {
    pub id: String, pub title: String, pub shows: Shows, pub project: String, pub owner: String, pub state: State,
    pub mine: bool,
    // Attending a meeting does not mean that its next action is waiting on you.
    pub personal: bool, pub meeting: bool, pub team_meeting: bool, pub duration: Option<u32>,
    /// Skipped, Stopped, or Not read yet, where its state isn't enough.
    pub label: Option<String>,
    itself: bool,
    /// It will start by itself. One that missed or failed won't: somebody has to look at it.
    pub auto: bool,
    /// Where it stands in time. For one that failed, that's when it failed.
    pub day: Option<NaiveDate>, pub time: Option<NaiveTime>,
    /// Its other days on the calendar: the next try, later days of its own, and what repeats.
    pub again: Vec<(NaiveDate, Option<NaiveTime>)>, weekdays: Option<Vec<u32>>, from: Option<NaiveDate>, every: Option<NaiveTime>,
    /// What stands where the date goes when it has none.
    pub instead: String,
    pub moves: u32,
    /// What's in doubt: nobody has looked since it was due, or its source doesn't have it any more.
    pub doubt: Vec<String>,
    pub note: String,
    words: String,
}

pub fn clock_text(t: NaiveTime) -> String { t.format("%H:%M").to_string() }
/// "5 Jan", with the year when it isn't this one.
pub fn short(d: NaiveDate, today: NaiveDate) -> String { if d.year() == today.year() || (d - today).num_days().abs() < 60 { d.format("%-d %b").to_string() } else { d.format("%-d %b %Y").to_string() } }
pub fn long(d: NaiveDate) -> String { d.format("%A %-d %B").to_string() }
fn at(d: NaiveDate, t: Option<NaiveTime>, today: NaiveDate) -> String { match t { Some(t) => format!("{} at {}", short(d, today), clock_text(t)), None => short(d, today) } }
pub fn next(d: NaiveDate, n: i64) -> NaiveDate { if n < 0 { d.checked_sub_days(Days::new(-n as u64)) } else { d.checked_add_days(Days::new(n as u64)) }.unwrap_or(d) }
/// Weeks start on Sunday.
pub fn sunday(d: NaiveDate) -> NaiveDate { next(d, -(d.weekday().num_days_from_sunday() as i64)) }
pub fn after_month(d: NaiveDate) -> NaiveDate { d.with_day(1).unwrap().checked_add_months(chrono::Months::new(1)).unwrap() }
pub fn many(n: usize, one: &str) -> String { format!("{n} {one}{}", if n == 1 { "" } else { "s" }) }
pub fn number(n: usize) -> String { if n < 1000 { n.to_string() } else { format!("{},{:03}", n / 1000, n % 1000) } }
fn full_stop(s: &str) -> String { let s = s.trim(); if s.is_empty() || s.ends_with(['.', '!', '?', '…']) { s.into() } else { format!("{s}.") } }

impl Plan {
    pub fn new(i: &Item, l: &List, map: &Map, c: Clock) -> Plan {
        let today = c.today();
        let shows = shows(i, map);
        let title = if shows == Shows::Nothing { PRIVATE.into() } else { i.title.split_whitespace().collect::<Vec<_>>().join(" ") };
        let failed = i.state == State::Failed;
        let bad = failed || i.state == State::Missed;
        // One that repeats within the day has no date, except the time that went by when it was skipped or stopped.
        let within = i.repeat.as_ref().is_some_and(|r| i.due.is_none() || r.minutes.is_some());
        let due = i.due.as_ref().filter(|_| !within || i.state == State::Missed);
        // A failed one that repeats has its next try in `due`, so it stands where it failed.
        let (day, time) = match (failed, i.outcome_on(c), due) {
            (true, Some((d, t)), Some(w)) if i.repeat.is_some() || w.day > d => (Some(d), t),
            (true, Some((d, t)), None) => (Some(d), t),
            (_, _, w) => (w.map(|w| w.day), w.and_then(|w| w.time)),
        };
        let mut again: Vec<_> = i.also_due.iter().map(|w| (w.day, w.time)).collect();
        if let Some(w) = due && Some(w.day) != day { again.push((w.day, w.time)) }
        let alive = matches!(i.state, State::Planned | State::Running | State::Missed | State::Failed);
        let r = i.repeat.as_ref().filter(|r| alive && !within && r.weekdays.is_some());
        let when = |t: i64| { let t = c.at(t); if t.date() == today { clock_text(t.time()) } else { format!("{} on {}", clock_text(t.time()), short(t.date(), today)) } };
        let last = l.sources.get(&i.source).and_then(|s| s.last()).map(when);
        let unchecked = i.unchecked(c.now).then(|| last.map_or("Not checked yet".into(), |t| format!("Not checked since {t}")));
        let gone = i.gone_since().map(|t| format!("Gone from its source since {}", when(t)));
        let mut p = Plan {
            personal: i.mine() || i.owner == list::YOU || i.for_you,
            meeting: i.meeting && shows == Shows::All,
            team_meeting: i.meeting && i.owner != list::YOU && shows == Shows::All,
            duration: i.duration_minutes.filter(|n| *n > 0 && shows == Shows::All),
            id: i.id.clone(), title, shows, project: i.project.clone(), owner: i.has.clone(), state: i.state, mine: i.mine(), label: i.label.clone(), itself: i.itself(), auto: i.itself() && !bad && i.state != State::Off,
            day, time, again, weekdays: r.and_then(|r| r.weekdays.clone()), from: due.map(|w| w.day), every: r.and_then(|r| r.time.as_deref()).and_then(|t| NaiveTime::parse_from_str(t, "%H:%M").ok()),
            instead: match (&i.repeat, i.state) { (_, State::Parked) => "Waits for a restart".into(), (Some(r), _) => r.text.clone(), (_, State::Waiting) => "No date".into(), _ => "Needs a date".into() },
            moves: i.moves, doubt: unchecked.into_iter().chain(gone).collect(), note: String::new(), words: String::new(),
        };
        if shows == Shows::All {
            p.note = p.says(i, l, due, today);
        } else {
            p.owner.clear();
            p.project = "Private".into();
            p.label = None;
            if p.day.is_none() { p.instead = "No date".into() }
        }
        let mut words = vec![&*p.title, &*p.project, &*p.owner, p.state_words(), p.how().0, &*p.note];
        if shows == Shows::All { words.extend([&i.question, &i.next_step, &i.why].into_iter().flatten().map(String::as_str)) }
        p.words = words.join(" ").to_lowercase();
        p
    }
    /// Extra details for the second line of the row.
    fn says(&self, i: &Item, l: &List, due: Option<&When>, today: NaiveDate) -> String {
        let all = self.shows == Shows::All;
        let mut v = vec![];
        let went = i.outcome.as_ref().filter(|o| all && o.result == "failed").and_then(|o| o.words.as_deref()).map(full_stop);
        match self.state {
            State::Failed => {
                let then = match due { Some(w) if self.day != Some(w.day) => Some(format!("Next try {}.", at(w.day, w.time, today))), _ if all => i.next_step.as_deref().map(full_stop), _ => None };
                v.push([went, then].into_iter().flatten().collect::<Vec<_>>().join(" "));
            }
            // Show the explanation supplied by the source.
            State::Missed | State::Waiting | State::Planned if self.label.is_some() && all && i.why.is_some() => v.extend(i.why.as_deref().map(full_stop)),
            State::Missed => v.push(match went {
                Some(w) => w,
                None if self.mine => "Still needs your decision.".into(),
                None => format!("{} to {}", self.owner, if i.itself() { "rebook the missed run." } else { "review the missed date." }),
            }),
            State::Waiting if all => if let Some(w) = &i.waits_for {
                let what = w.what.trim_end_matches('.');
                let what = what.strip_prefix("The ").map_or(what.into(), |w| format!("the {w}"));
                v.push(format!("Waiting for {what}{}", w.watcher.as_deref().map_or(String::new(), |w| if w == list::YOU { " · You’re watching".into() } else { format!(" · {w} watching") })));
            },
            _ => {}
        }
        if i.has != i.owner { v.push(format!("Now with {}", the(&i.has, l))) }
        v.extend(self.doubt.iter().cloned());
        v.retain(|s| !s.is_empty());
        v.join(" · ")
    }
    pub fn missed(&self) -> bool { self.state == State::Missed }
    pub fn failed(&self) -> bool { self.state == State::Failed }
    pub fn bad(&self) -> bool { self.missed() || self.failed() }
    fn waits(&self) -> bool { self.state == State::Waiting && !self.mine }
    /// Off and done are counted under "About this list". What's off has a view of its own, opened from there.
    pub fn over(&self) -> bool { matches!(self.state, State::Off | State::Done) }
    fn coming(&self) -> bool { match self.state { State::Planned | State::Running | State::Missed | State::Failed => true, State::Waiting => self.day.is_some(), _ => false } }
    fn within(&self, from: NaiveDate, to: NaiveDate) -> bool { self.days(from, to).next().is_some() }
    fn holds(&self, view: usize, today: NaiveDate) -> bool {
        if view == OFF { return self.state == State::Off }
        if self.over() { return false }
        match view {
            UPCOMING => self.coming(),
            NEXT => self.coming() && !self.missed() && [self.day.filter(|_| !self.failed())].into_iter().flatten().chain(self.again.iter().map(|a| a.0)).any(|d| d >= today && d < next(today, 7)),
            SOMEBODY => self.coming() && !self.auto,
            ITSELF => self.coming() && self.auto,
            YOU => self.mine && self.state != State::Parked,
            MISSED => self.missed(),
            FAILED => self.failed(),
            WAITING => self.state == State::Waiting,
            NO_DATE => self.state == State::NeedsDate,
            _ => self.state == State::Parked,
        }
    }
    /// How it starts, its icon, and its color.
    pub fn how(&self) -> (&str, &'static str, Ink) {
        let by = if self.auto { ("Starts by itself", "clock-3") } else { ("Somebody has to do this", "mouse-pointer-click") };
        if self.failed() { ("Failed · Needs review", "ban", Ink::Bad) }
        else if self.state == State::Off { ("Switched off", "clock-3", Ink::Mut) }
        else if let Some(l) = &self.label { if self.missed() { (l, "circle-alert", Ink::Bad) } else { (l, "timer", Ink::Mut) } }
        else if self.mine { ("Waiting on you", "circle-dot", Ink::Gold) }
        else { (by.0, by.1, if self.auto && !self.waits() { Ink::Blue } else { Ink::Mut }) }
    }
    /// The same in a word or two, for a day's lines.
    fn state_words(&self) -> &str {
        if let Some(l) = &self.label { return l }
        match self.state {
            State::Failed => "Failed", State::Missed => "Missed", State::Parked => "Parked", State::NeedsDate => "Needs a date", State::Off => "Switched off",
            _ if self.mine => "Waiting on you", State::Waiting => "Waiting", _ if self.auto => "Starts by itself", _ => "Needs somebody",
        }
    }
    fn mark(&self, day: Option<NaiveDate>) -> (&'static str, Ink) {
        // A day it's still to come on isn't the day it went wrong.
        if self.bad() && day == self.day { return if self.failed() { ("ban", Ink::Bad) } else { ("circle-alert", Ink::Bad) } }
        if self.mine { ("circle-dot", Ink::Gold) }
        else if self.waits() { ("timer", Ink::Mut) }
        else if self.auto || self.bad() && self.itself { ("clock-3", Ink::Blue) }
        else { ("mouse-pointer-click", Ink::Mut) }
    }
    fn rank(&self) -> u8 { if self.missed() { 0 } else if self.failed() { 1 } else if self.day.is_some() { 2 } else { match self.state { State::Waiting => 4, State::NeedsDate => 5, _ => 3 } } }
    /// Every day it's on from one day to another, both counted.
    pub fn days(&self, from: NaiveDate, to: NaiveDate) -> impl Iterator<Item = (NaiveDate, Option<NaiveTime>)> + '_ {
        let mut v: Vec<_> = self.day.map(|d| (d, self.time)).into_iter().chain(self.again.iter().copied()).filter(|d| d.0 >= from && d.0 <= to).collect();
        if let (Some(w), Some(first)) = (&self.weekdays, self.from) {
            let mut d = next(first, 1).max(from);
            while d <= to {
                if w.contains(&d.weekday().num_days_from_sunday()) && !v.iter().any(|x| x.0 == d) { v.push((d, self.every)) }
                d = next(d, 1);
            }
        }
        v.into_iter()
    }
    /// Where the date goes: only the time for today and tomorrow, since the heading above has the day.
    fn stamp(&self, today: NaiveDate) -> String {
        match (self.day, self.time) {
            (None, _) => { let mut c = self.instead.chars(); c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect()) }
            (Some(d), Some(t)) if !self.bad() && (d == today || d == next(today, 1)) => clock_text(t),
            (Some(d), Some(t)) => format!("{} · {}", short(d, today), clock_text(t)),
            (Some(d), None) => short(d, today),
        }
    }
    fn tip(&self, today: NaiveDate) -> String {
        let mut v = vec![self.title.clone(), self.project.clone(), self.owner.clone(), self.day.map_or(self.instead.clone(), |d| at(d, self.time, today)), self.state_words().into()];
        if self.moves >= 2 { v.push(format!("Date moved {} times", self.moves)) }
        let mut lines = String::new();
        for part in v.iter().filter(|s| !s.trim().is_empty()) {
            if lines.lines().any(|line| line.eq_ignore_ascii_case(part)) { continue; }
            if !lines.is_empty() { lines.push('\n'); }
            lines.push_str(part);
        }
        lines
    }
}

fn shows(i: &Item, map: &Map) -> Shows {
    if map.held { return Shows::Nothing }
    let chats = || [&i.chat, &i.open_chat].into_iter().flatten();
    if chats().any(|c| map.chats.get(&c.id).map_or(map.incomplete, |c| c.1)) { return Shows::Nothing }
    // Private by the list, and with a chat of its own the map doesn't have, so the cards' check never saw it.
    if i.private && i.chat.as_ref().is_some_and(|c| !map.chats.contains_key(&c.id)) { return Shows::Nothing }
    if i.private { Shows::Name } else { Shows::All }
}
/// "the testing lead", but "the PC lead" and "the Harbor lead", which have a name in them.
pub fn the(owner: &str, l: &List) -> String {
    if owner == list::YOU { return "you".into() }
    let first = owner.split(' ').next().unwrap_or_default();
    let named = l.projects.iter().any(|p| owner.to_lowercase().starts_with(&p.name.to_lowercase())) || first.chars().skip(1).any(char::is_uppercase);
    let mut c = owner.chars();
    if named { format!("the {owner}") } else { format!("the {}", c.next().map_or(String::new(), |f| f.to_lowercase().chain(c).collect())) }
}

/// Which heading an item goes under.
fn heading(p: &Plan, today: NaiveDate) -> &'static str {
    let Some(d) = p.day.filter(|_| !p.bad()) else {
        return match p.state { State::Missed => "Missed", State::Failed => "Failed", State::Waiting => "Waiting", State::NeedsDate => "Needs a date", State::Parked => "Parked", _ if p.instead == "Needs a date" => "No day given", _ => "Repeats" }
    };
    if d < today { "Earlier" } else if d == today { "Today" } else if d == next(today, 1) { "Tomorrow" } else if d <= next(sunday(today), 6) { "This week" } else { "Later" }
}

/// How wide words are, by the word, so a long list doesn't shape the same ones again.
pub struct Widths<'a> { pub known: &'a mut HashMap<(u8, Box<str>), f32>, pub shape: &'a mut dyn FnMut(&str, usize) -> f32 }
/// Weights as `text::WEIGHTS` numbers them.
pub const PLAIN: usize = 0;
pub const BOLD: usize = 3;
impl Widths<'_> {
    fn word(&mut self, w: &str, weight: usize) -> f32 {
        if let Some(x) = self.known.get(&(weight as u8, w.into())) { return *x }
        let x = (self.shape)(w, weight);
        self.known.insert((weight as u8, w.into()), x);
        x
    }
    pub fn of(&mut self, s: &str, weight: usize, px: f32) -> f32 {
        let space = self.word(" ", weight);
        s.split(' ').enumerate().map(|(i, w)| self.word(w, weight) + if i > 0 { space } else { 0. }).sum::<f32>() * px
    }
    /// Cut between words into at most this many lines. A word too long for a line is cut in it, with an ellipsis.
    pub fn fit(&mut self, s: &str, room: f32, lines: usize, weight: usize, px: f32) -> Vec<String> {
        let room = (room - 3.).max(px);
        let words: Vec<&str> = s.split_whitespace().collect();
        let (space, dots) = (self.word(" ", weight) * px, self.word("…", weight) * px);
        let (mut out, mut i) = (vec![], 0);
        while i < words.len() && out.len() < lines {
            let last = out.len() + 1 == lines;
            let rest = words[i..].join(" ");
            if self.of(&rest, weight, px) <= room { out.push(rest); return out }
            let (mut line, mut x) = (String::new(), 0.);
            while i < words.len() {
                let w = self.word(words[i], weight) * px;
                let more = x + if line.is_empty() { 0. } else { space } + w;
                if more + if last { dots } else { 0. } > room { break }
                if !line.is_empty() { line.push(' ') }
                line += words[i];
                x = more;
                i += 1;
            }
            if line.is_empty() {
                // One word wider than the line. What's above it, if anything, keeps the line before.
                for c in words[i].chars() { line.push(c); if self.of(&line, weight, px) + dots > room { line.pop(); break } }
                out.push(line + "…");
                return out
            }
            if last { line.truncate(line.trim_end_matches([',', ';', ':', ' ']).len()); line.push('…') }
            out.push(line);
        }
        out
    }
}

/// Match Library's toolbar and row spacing. Extra width goes to the contents.
pub fn sizes(w: f32, h: f32, hidden: bool, chips: bool, view: usize) -> RoadSizes {
    let t = if w <= 1430. { 0 } else if w < 1700. { 1 } else if w < 2200. { 2 } else { 3 };
    let of = |v: [f32; 4]| v[t];
    let short = h <= 830.;
    let side = if hidden || w < 900. { 0. } else { (w * 0.158).clamp(274., 334.).round() };
    let gap = 16.;
    let main = w - side - 2. * gap;
    let pad = 10.;
    let (base, small) = if t == 0 { (14., 13.) } else { (15., 14.) };
    let top = 48.;
    let (title_top, title_high, title_below) = (10., 32., 10.);
    let chips = if chips { of([30., 44., 44., 46.]) } else { 0. };
    let body = h - top - title_top - title_high - title_below - chips;
    let (head, pager) = (28., 40.);
    // The list's columns, and the gap between them.
    let inner = main - 2. * pad;
    let (between, project, owner, how, when) = if view == PARKED { (of([9., 15., 22., 22.]), inner * 0.15, inner * 0.35, 0., 20.) }
        else if main <= 700. { (7., 102., 0., 175., 95.) }
        else if main <= 920. { (7., inner * 0.17, 0., 188., 100.) }
        else if main <= 1090. { (11., inner * 0.14, inner * 0.12, 200., 105.) }
        else { (of([9., 15., 22., 22.]), inner * 0.15, inner * 0.13, (inner * 0.19).max(218.), (inner * 0.10).max(115.)) };
    let when_x = main - pad - when;
    let how_x = when_x - between - how;
    let owner_x = if owner > 0. { how_x - if how > 0. { between } else { 0. } - owner } else { how_x };
    let project_x = owner_x - between - project;
    // A day's columns.
    let (chat, day_pad, day_gap) = if t == 0 { (88., 6., 8.) } else { (118., 12., 12.) };
    let day = main - chat - 2. * day_pad;
    let (time, parts, first) = if t == 0 { (3.25 * small, [0.11, 0.11, 0.17], [1., 1.1]) } else { (4. * small, [0.12, 0.11, 0.16], [1.12, 1.]) };
    // The longest status must clear the next column even at the sidebar breakpoint.
    let widths = [day * parts[0], day * parts[1], (day * parts[2]).max(10. * small)];
    let left = day - time - widths.iter().sum::<f32>() - 5. * day_gap;
    let title_w = left * first[0] / (first[0] + first[1]);
    let title_x = day_pad + time + day_gap;
    let xs = widths.iter().fold(vec![title_x + title_w + day_gap], |mut v, p| { v.push(v[v.len() - 1] + p + day_gap); v });
    let icon = 18.;
    let available = project_x - between - pad - icon - 10.;
    let action_w = if view != PARKED && available >= 550. { (available - between) * 0.50 } else { 0. };
    RoadSizes {
        base, small, mid: 15., title: 20.,
        top, side, gap, main, title_top, title_high, title_below, chips,
        head, group: 28., row: 32., pager, page: (body - head - pager).max(0.),
        pad, icon, title_w: if action_w > 0. { available - between - action_w } else { available }, action_w, between,
        project_x, project_w: project, owner_x, owner_w: owner, how_x, how_w: how, when_x, when_w: when,
        bar: 40., week_head: 28.,
        grid: body - pager,
        day_title_x: title_x, day_title_w: title_w, day_project_x: xs[0], day_project_w: day * parts[0], day_owner_x: xs[1], day_owner_w: day * parts[1],
        day_state_x: xs[2], day_state_w: widths[2], day_next_x: xs[3], day_next_w: main - chat - day_pad - xs[3], chat_w: chat,
        compact: t == 0, short,
    }
}

/// One open item's details, as they go on the screen.
#[derive(Default, Clone, PartialEq, Debug)]
pub struct Detail {
    pub title: SharedString, pub when: SharedString, pub tint: Color, pub hint: SharedString, pub private: bool,
    pub left: Vec<RoadPart>, pub right: Vec<RoadPart>, pub moves: Vec<RoadPart>, pub passed: SharedString, pub facts: Vec<RoadPart>,
    pub how: SharedString, pub how_icon: SharedString, pub how_ink: Ink, pub chat: SharedString, pub chat_shown: bool, pub report: SharedString,
}

/// Everything on the page. Two that are the same need no drawing.
#[derive(Default, Clone, PartialEq)]
pub struct Shown {
    pub sizes: RoadSizes, pub views: Vec<RoadView>, pub views_high: f32, pub groups: Vec<RoadGroup>, pub groups_name: String, pub groups_count: String, pub groups_none: String, pub quick: String,
    pub name: String, pub count: String, pub can_calendar: bool, pub sorted: String, pub chips: Vec<RoadChoice>,
    pub pages: String, pub page: usize, pub of: usize, pub none: String, pub none_code: String, pub none_text: String,
    pub rows: Vec<RoadRow>, pub detail: Detail, pub when: String, pub in_range: String,
    pub days: Vec<RoadCell>, pub hours: Vec<RoadCell>, pub events: Vec<RoadEvent>, pub table: f32, pub today_x: f32, pub today_w: f32, pub now_y: f32,
}

pub struct Board { pub list: Arc<List>, pub clock: Clock, pub plans: Vec<Plan>, pub map: Map }
impl Board {
    pub fn new(list: Arc<List>, clock: Clock, map: Map) -> Board {
        let plans = list.items.iter().map(|i| Plan::new(i, &list, &map, clock)).collect();
        Board { list, clock, plans, map }
    }
    pub fn plan(&self, id: &str) -> Option<&Plan> { self.plans.iter().find(|p| p.id == id) }
    pub fn item(&self, id: &str) -> Option<&Item> { self.list.items.iter().find(|i| i.id == id) }
    pub fn visible_item(&self, id: &str) -> Option<&Item> {
        if self.plan(id)?.shows != Shows::All { return None }
        self.item(id)
    }
    fn key<'a>(&self, p: &'a Plan, h: &Here) -> &'a str { if h.by_owner { &p.owner } else { &p.project } }

    /// What the view, the search, and the filters leave, before the projects or owners picked at the side.
    fn common(&self, h: &Here) -> Vec<&Plan> {
        let today = self.clock.today();
        let saturday = next(sunday(today), 6);
        let far = NaiveDate::MAX;
        let words: Vec<String> = h.query.to_lowercase().split_whitespace().map(Into::into).collect();
        self.plans.iter().filter(|p| {
            h.scope.includes(p) && p.holds(h.view, today)
                && match h.span { 0 => true, 1 => p.within(today, today), 2 => p.within(next(today, 1), next(today, 1)), 3 => p.within(today, saturday), _ => p.day.is_some_and(|d| d > saturday && d < far) || p.again.iter().any(|a| a.0 > saturday) }
                && match h.work { 0 => true, 1 => !p.auto, 2 => p.auto, 3 => p.state == State::Waiting, _ => p.moves >= 2 }
                && words.iter().all(|w| p.words.contains(w))
        }).collect()
    }
    /// What's shown, in order.
    pub fn found(&self, h: &Here) -> Vec<&Plan> {
        let mut v = self.common(h);
        v.retain(|p| h.pick.is_empty() || h.pick.iter().any(|k| k == self.key(p, h)));
        let when = |p: &Plan| (p.day, p.time.is_some(), p.time.is_none() && !p.mine, p.time);
        v.sort_by(|a, b| a.rank().cmp(&b.rank()).then_with(|| {
            let by_day = when(a).cmp(&when(b)).then_with(|| a.title.cmp(&b.title));
            let o = match h.sort { 0 => by_day, 1 => a.title.to_lowercase().cmp(&b.title.to_lowercase()), 2 => a.project.cmp(&b.project), 3 => a.owner.cmp(&b.owner), 4 => a.auto.cmp(&b.auto), _ => when(b).cmp(&when(a)) }.then(by_day);
            if h.down { o.reverse() } else { o }
        }).then_with(|| a.id.cmp(&b.id)));
        v
    }
    pub fn projects<'a>(&self, found: &[&'a Plan], h: &Here) -> Vec<(&'a str, usize)> {
        let mut n: HashMap<&str, usize> = HashMap::new();
        for p in found { *n.entry(&p.project).or_default() += 1 }
        let mut v: Vec<_> = n.into_iter().collect();
        v.sort_by(|a, b| if h.sort == 2 { a.0.cmp(b.0) } else { b.1.cmp(&a.1).then(a.0.cmp(b.0)) });
        v
    }
    /// A day's items: personal plans come first, then what went wrong, then the rest by the clock.
    fn on(&self, found: &[&Plan], from: NaiveDate, to: NaiveDate) -> HashMap<NaiveDate, Vec<(usize, Option<NaiveTime>)>> {
        let mut m: HashMap<NaiveDate, Vec<(usize, Option<NaiveTime>)>> = HashMap::new();
        for (i, p) in found.iter().enumerate() { for (d, t) in p.days(from, to) { m.entry(d).or_default().push((i, t)) } }
        for (d, v) in &mut m { v.sort_by_key(|(i, t)| { let p = found[*i]; let bad = p.bad() && p.day == Some(*d); (if p.mine { 0 } else if bad && p.missed() { 1 } else if bad { 2 } else { 3 }, *t, *i) }) }
        m
    }
    pub fn range(h: &Here) -> (NaiveDate, NaiveDate) {
        match h.range { MONTH => (h.month(), next(after_month(h.day), -1)), WEEK => (sunday(h.day), next(sunday(h.day), 6)), _ => (h.day, h.day) }
    }
    pub fn range_name(h: &Here) -> String {
        let (a, b) = Board::range(h);
        match h.range { MONTH => a.format("%B %Y").to_string(), WEEK => format!("{} – {}", if a.month() == b.month() { a.format("%-d").to_string() } else { a.format("%-d %b").to_string() }, b.format("%-d %B %Y")), _ => long(h.day) }
    }

    /// The whole page. `h` gets the page the open item is on.
    pub fn show(&self, h: &mut Here, w: f32, high: f32, text: &mut Widths) -> Shown {
        let today = self.clock.today();
        let common = self.common(h);
        let found = self.found(h);
        let chips = self.chips(h);
        let m = sizes(w, high, h.hidden, !chips.is_empty(), h.view);
        let mut s = Shown { name: if h.view == ITSELF { "Automatic jobs" } else { VIEWS[h.view] }.into(), can_calendar: !only_a_list(h.view), sorted: if h.view == PARKED { if h.sort == 2 { "Name" } else { "Most checks" } } else { SORTS[h.sort] }.into(), chips, ..Default::default() };
        s.count = number(if h.view == PARKED { self.projects(&found, h).len() } else { found.len() });
        self.side(h, &common, today, high, &mut s);
        let calendar = h.calendar && !only_a_list(h.view);
        if calendar {
            s.when = Board::range_name(h);
            let (a, b) = Board::range(h);
            s.in_range = format!("{} · {}", many(found.iter().filter(|p| p.within(a, b)).count(), "item"), s.when);
        }
        // Keep the date grid usable before the first plan is saved.
        let grid = calendar && !h.narrowed() && h.view == UPCOMING &&
            (matches!(h.range, WEEK | DAY) && !self.plans.is_empty() ||
             matches!(h.range, MONTH | WEEK | DAY) && self.list.unread == 0 && self.list.sources.values().all(|s| s.read));
        if found.is_empty() && !grid { self.nothing(h, &mut s) }
        else {
            if h.view == PARKED { self.parked(h, &found, &m, text, &mut s) }
            else if !calendar { self.listed(h, &found, &m, text, &mut s) }
            else if h.range == MONTH { self.month(h, &found, &m, text, &mut s) }
            else if matches!(h.range, WEEK | DAY) { self.week(h, &found, &m, text, &mut s) }
            else { self.day(h, &found, &m, text, &mut s) }
        }
        if let Some(id) = &h.open && let (Some(p), Some(i)) = (self.plan(id), self.item(id)) && h.scope.includes(p) { s.detail = self.detail(p, i, h.calendar) }
        // Keep the full, already privacy-filtered description for accessibility.
        // Only add information missing from the visible row to the pointer card.
        for row in &mut s.rows {
            if row.tip.is_empty() { continue; }
            let (project_room, owner_room) = match row.kind {
                1 => (m.project_w - 18., m.owner_w),
                5 => (m.day_project_w - 18., m.day_owner_w),
                _ => (0., m.main * 0.18),
            };
            let shown = |value: &str, part: &str| value.split_whitespace().eq(part.split_whitespace());
            let mut extra = String::new();
            for part in row.tip.lines() {
                if shown(&row.title, part) || shown(&row.note, part) || shown(&row.when, part)
                    || shown(&row.how, part) || shown(&row.hint, part)
                    || (shown(&row.project, part) && text.of(part, PLAIN, m.small) <= project_room)
                    || (shown(&row.owner, part) && text.of(part, PLAIN, m.small) <= owner_room)
                    || (shown(&row.next, part) && (row.kind != 1 || text.of(part, PLAIN, m.small) <= m.action_w))
                { continue; }
                if !extra.is_empty() { extra.push('\n'); }
                extra.push_str(part);
            }
            row.extra = extra.into();
        }
        s.sizes = m;
        s
    }

    fn chips(&self, h: &Here) -> Vec<RoadChoice> {
        let chip = |code: String, text: &str| RoadChoice { code: code.into(), text: text.into(), on: true, ..Default::default() };
        let mut v: Vec<_> = h.pick.iter().map(|p| chip(format!("choose/{p}"), p)).collect();
        if h.span > 0 { v.push(chip("span/0".into(), SPANS[h.span])) }
        if h.work > 0 { v.push(chip("work/0".into(), WORK[h.work])) }
        if v.is_empty() { return v }
        if v.len() > 3 { let n = v.len() - 3; v.truncate(3); v.push(RoadChoice { code: "chips".into(), text: format!("+{}", many(n, "filter")).into(), ..Default::default() }) }
        v.push(RoadChoice { code: "clear".into(), text: "Clear filters".into(), head: true, ..Default::default() });
        v
    }

    fn side(&self, h: &Here, common: &[&Plan], today: NaiveDate, high: f32, s: &mut Shown) {
        let short = high <= 830.;
        let w = 1.;
        let mut y = 0.;
        // A low window puts four short ones two to a line, so the projects below keep some room.
        let order: Vec<Vec<usize>> = if short { vec![vec![0], vec![1], vec![2], vec![3], vec![4], vec![5, 6], vec![7, 9], vec![8]] } else { (0..10).map(|i| vec![i]).collect() };
        for line in order {
            let mut tall = 0f32;
            for (k, v) in line.iter().enumerate() {
                let of: Vec<&Plan> = self.plans.iter().filter(|p| h.scope.includes(p) && p.holds(*v, today)).collect();
                let n = if *v == PARKED { of.iter().map(|p| &p.project).collect::<HashSet<_>>().len() } else { of.len() };
                let split = if *v == YOU { self.split(&of, today) } else { String::new() };
                let each = 30. + if split.is_empty() { 0. } else { 17. };
                tall = tall.max(each);
                let ink = match *v { ITSELF => Ink::Blue, YOU => Ink::Gold, MISSED | FAILED => Ink::Bad, _ => Ink::Dim };
                s.views.push(RoadView {
                    code: format!("view/{}", VIEWS[*v]).into(), name: if *v == ITSELF { "Automatic jobs" } else { VIEWS[*v] }.into(), split: split.into(), icon: ICONS[*v].into(), count: number(n).into(),
                    ink: match *v { UPCOMING | ITSELF => Ink::Blue, YOU => Ink::Gold, MISSED | FAILED => Ink::Bad, _ => Ink::Mut },
                    count_ink: if n == 0 { Ink::Dim } else { ink }, on: h.view == *v, x: k as f32 * w / line.len() as f32, y, w: w / line.len() as f32, h: each,
                });
            }
            y += tall + 2.;
        }
        // Slint owns the space on both sides of the list. Exclude the trailing row gap.
        s.views_high = (y - 2.).max(0.);

        let mut n: HashMap<&str, usize> = HashMap::new();
        for p in common { *n.entry(self.key(p, h)).or_default() += 1 }
        let narrow = h.narrow.trim().to_lowercase();
        let mut v: Vec<_> = n.into_iter().filter(|(k, _)| k.to_lowercase().contains(&narrow) && (h.quick == 0 || common.iter().any(|p| self.key(p, h) == *k && if h.quick == 1 { p.state == State::Waiting } else { p.moves >= 2 }))).collect();
        v.sort_by(|a, b| if h.order == 1 { a.0.cmp(b.0) } else { b.1.cmp(&a.1).then(a.0.cmp(b.0)) });
        let what = if h.by_owner { "owners" } else { "projects" };
        s.groups_name = if h.order == 1 { if h.by_owner { "Owners" } else { "Projects" } } else if h.view == PARKED { "Most checks" } else { "Most items" }.into();
        s.groups_count = number(v.len());
        if v.is_empty() { s.groups_none = format!("No matching {what}") }
        s.quick = if h.quick == 0 { "" } else { QUICK[h.quick] }.into();
        if h.folded { v.clear() }
        s.groups = v.into_iter().map(|(k, n)| RoadGroup {
            code: format!("choose/{k}").into(), name: k.into(), count: number(n).into(), on: h.pick.iter().any(|p| p == k), letter: letter(k),
            tint: if h.by_owner { Color::default() } else { self.map.tint(k) }, icon: if h.by_owner && k == "You" { "circle-dot" } else { "" }.into(), logo: if h.by_owner { Image::default() } else { self.map.logo(k) },
        }).collect();
    }
    fn split(&self, of: &[&Plan], today: NaiveDate) -> String {
        let n = |f: &dyn Fn(NaiveDate) -> bool| of.iter().filter(|p| p.day.is_some_and(f)).count();
        [(n(&|d| d < today), "earlier"), (n(&|d| d == today), "today"), (n(&|d| d > today), "later"), (of.iter().filter(|p| p.day.is_none()).count(), "with no date")].into_iter().filter(|x| x.0 > 0).map(|(n, w)| format!("{n} {w}")).collect::<Vec<_>>().join(" · ")
    }

    fn nothing(&self, h: &Here, s: &mut Shown) {
        if h.view == ITSELF && h.scope == Scope::Mine && !h.narrowed()
            && self.plans.iter().any(|p| Scope::Team.includes(p) && p.holds(ITSELF, self.clock.today()))
        {
            s.none = "No automatic jobs assigned to you.".into();
            s.none_code = "scope/team".into();
            s.none_text = "See team jobs".into();
            return
        }
        // A source that has never been read isn't the same as nothing planned.
        let unread = self.list.sources.values().find(|s| s.last_read.is_none());
        s.none = if !h.query.trim().is_empty() { format!("No plans match “{}”", h.query.trim()) } else if h.narrowed() { "No plans match these filters.".into() } else if let Some(u) = unread { format!("{} not read yet.", u.name) } else {
            ["No upcoming plans.", "Nothing due in the next seven days.", "No work needs a person right now.", "No automatic starts.", "Nothing is waiting on you.", "Nothing missed.", "No failed jobs.", "No work waiting on anything.", "Every open item has a date or a reason to wait.", "No parked projects.", "Nothing is switched off."][h.view].into()
        };
        (s.none_code, s.none_text) = if h.narrowed() { ("reset".into(), "Clear search and filters".into()) } else if h.view != UPCOMING { ("view/Upcoming".into(), "See upcoming plans".into()) } else { Default::default() };
    }

    fn row(&self, p: &Plan, h: &Here, m: &RoadSizes, text: &mut Widths) -> RoadRow {
        let today = self.clock.today();
        let moved = if p.moves >= 2 { p.moves.to_string() } else { String::new() };
        let room = m.title_w - if p.shows == Shows::All { 0. } else { 26. } - if moved.is_empty() { 0. } else { 26. + text.of(&moved, PLAIN, m.small) };
        let title = text.fit(&p.title, room, 1, BOLD, m.base);
        // A named private plan can show its title, never its question, next step or reason.
        let action = self.item(&p.id).filter(|_| p.shows == Shows::All).and_then(|i| {
            let first = if p.mine { [&i.question, &i.next_step] } else { [&i.next_step, &i.question] };
            first.into_iter().filter_map(|s| s.as_deref()).map(str::trim)
                .find(|s| !s.is_empty() && !s.eq_ignore_ascii_case(&p.title) && !p.note.contains(s))
        }).unwrap_or_default();
        let sub = if m.action_w == 0. && p.note.is_empty() { action } else { &p.note };
        let note = if sub.is_empty() { vec![] } else { text.fit(sub, room, 1, PLAIN, m.small) };
        let mut tip = p.tip(today);
        for info in [p.note.as_str(), action] {
            if !info.is_empty() && !tip.lines().any(|line| line.eq_ignore_ascii_case(info)) {
                tip.push('\n');
                tip.push_str(info);
            }
        }
        let tall = if note.is_empty() { m.row } else { 44. };
        let (how, how_icon, how_ink) = p.how();
        let ink = if p.bad() { Ink::Bad } else { Ink::Dim };
        RoadRow {
            kind: 1, code: format!("pick/{}", p.id).into(), height: tall.max(m.row).round(), on: h.open.as_ref() == Some(&p.id), title: title.join("\n").into(), note: note.join("\n").into(), moved: moved.into(), tip: tip.into(),
            tint: self.map.tint(&p.project), letter: letter(&p.project), icon: if p.missed() { "circle-alert" } else if p.failed() { "ban" } else { "" }.into(), logo: self.map.logo(&p.project),
            project: p.project.as_str().into(), owner: p.owner.as_str().into(), how: how.into(), how_icon: how_icon.into(), how_ink, when: p.stamp(today).into(), when_ink: ink, private: p.shows != Shows::All,
            next: action.into(), extra: Default::default(), hint: Default::default(), chat: Default::default(), count: Default::default(), shut: false,
        }
    }
    fn listed(&self, h: &mut Here, found: &[&Plan], m: &RoadSizes, text: &mut Widths, s: &mut Shown) {
        let today = self.clock.today();
        let by_day = matches!(h.sort, 0 | 5);
        let mut many: HashMap<&str, usize> = HashMap::new();
        for p in found { *many.entry(heading(p, today)).or_default() += 1 }
        let mut pages: Vec<Vec<RoadRow>> = vec![];
        let (mut last, mut left, mut picked) = ("", 0f32, None);
        for p in found {
            let row = self.row(p, h, m, text);
            let name = if by_day || p.bad() { heading(p, today) } else { "" };
            if pages.is_empty() || left < row.height + if name != last && !name.is_empty() { m.group } else { 0. } { pages.push(vec![]); last = ""; left = m.page }
            let page = pages.last_mut().unwrap();
            if name != last && !name.is_empty() {
                let day = match name { "Today" => Some(today), "Tomorrow" => Some(next(today, 1)), _ => None };
                page.push(RoadRow { height: m.group, title: name.into(), note: day.map_or(String::new(), |d| d.format("%a %-d %b").to_string()).into(), count: number(many[name]).into(), when_ink: if p.bad() { Ink::Bad } else { Ink::Plain }, ..Default::default() });
                left -= m.group;
            }
            last = name;
            left -= row.height;
            let on = row.on;
            page.push(row);
            if on { page.push(RoadRow { kind: 4, code: p.id.as_str().into(), ..Default::default() }); picked = Some(pages.len() - 1) }
        }
        h.page = picked.unwrap_or(h.page.min(pages.len() - 1));
        (s.page, s.of) = (h.page, pages.len());
        s.pages = format!("Page {} of {}", h.page + 1, pages.len());
        s.rows = pages.swap_remove(h.page);
    }
    fn parked(&self, h: &Here, found: &[&Plan], m: &RoadSizes, text: &mut Widths, s: &mut Shown) {
        for (project, n) in self.projects(found, h) {
            let on = h.parked.as_deref() == Some(project);
            let p = self.list.projects.iter().find(|p| p.name == project);
            let since = p.and_then(|p| p.parked_on).map_or("Waits for a restart".into(), |d| format!("Parked since {}", short(d, self.clock.today())));
            s.rows.push(RoadRow { kind: 2, code: format!("project/{project}").into(), height: m.row, on, title: project.into(), owner: since.into(), project: n.to_string().into(), tint: self.map.tint(project), letter: letter(project), logo: self.map.logo(project), ..Default::default() });
            if !on { continue }
            if let Some(why) = p.and_then(|p| p.why.as_deref()) { s.rows.push(RoadRow { kind: 6, height: 44., title: text.fit(why, m.main - 60., 2, PLAIN, m.small).join("\n").into(), ..Default::default() }) }
            for p in found.iter().filter(|p| p.project == project) {
                let on = h.open.as_ref() == Some(&p.id);
                let title = text.fit(&p.title, m.main * 0.5 - 60., 2, BOLD, m.base);
                let step = self.item(&p.id).filter(|_| p.shows == Shows::All).and_then(|i| i.next_step.as_deref().or(i.question.as_deref())).unwrap_or_default();
                let step = text.fit(step, m.main * 0.31 - 20., 2, PLAIN, m.small);
                let tall = (title.len() as f32 * m.base * 1.22).max(step.len() as f32 * m.small * 1.3) + 10.;
                s.rows.push(RoadRow { kind: 3, code: format!("pick/{}", p.id).into(), height: tall.max(m.row).round(), on, title: title.join("\n").into(), owner: p.owner.as_str().into(), next: step.join("\n").into(), tip: p.tip(self.clock.today()).into(), ..Default::default() });
                if on { s.rows.push(RoadRow { kind: 4, code: p.id.as_str().into(), ..Default::default() }) }
            }
        }
    }
    /// The chat that opens, if the map has it, and what to say when it isn't the item's own or can't be opened.
    fn chat(&self, i: &Item) -> (SharedString, String) {
        if shows(i, &self.map) != Shows::All { return Default::default() }
        let to = i.open_chat.as_ref().filter(|c| self.map.chats.contains_key(&c.id));
        let own = i.chat.as_ref().zip(i.open_chat.as_ref()).is_some_and(|(a, b)| a.id == b.id);
        let gone = i.chat.as_ref().and_then(|c| c.state.as_deref()).filter(|s| *s != "open").map(|s| if s == "gone" { "This chat is gone." } else { "This chat is closed." });
        let hint = match (gone, to) {
            (Some(g), Some(_)) if !own => format!("{g} Open chat takes you to {}.", if i.mine() { "yours".into() } else { format!("{}’s chat", the(&i.has, &self.list)) }),
            (g, None) if i.open_chat.is_some() => [g.unwrap_or_default(), "The map doesn’t have the chat to open."].join(" ").trim().into(),
            (Some(g), None) => format!("{g} Nobody’s chat is open for it."),
            _ => String::new(),
        };
        (to.map_or_else(Default::default, |_| format!("chat/{}", i.id).into()), hint)
    }

    fn day(&self, h: &Here, found: &[&Plan], m: &RoadSizes, text: &mut Widths, s: &mut Shown) {
        let mut v = self.on(found, h.day, h.day).remove(&h.day).unwrap_or_default();
        if v.is_empty() { s.none = "Nothing planned for this day.".into(); return }
        // Those with no time come first, personal plans first, then the rest by the clock.
        v.sort_by_key(|(i, t)| (t.is_some(), t.is_none() && !found[*i].mine, *t));
        for (k, t) in v {
            let p = found[k];
            let i = self.item(&p.id).unwrap();
            let on = h.open.as_ref() == Some(&p.id);
            let (icon, ink) = p.mark(Some(h.day));
            let icon = if icon == "timer" || ink != Ink::Mut { icon } else { "mouse-pointer-click" };
            let title = text.fit(&p.title, m.day_title_w - 22., 3, BOLD, m.base);
            let (chat, hint) = self.chat(i);
            let step = i.next_step.as_deref().filter(|_| p.shows == Shows::All).unwrap_or_default();
            let step = text.fit(step, m.day_next_w, 3, PLAIN, m.small);
            let hint = if hint.is_empty() { vec![] } else { text.fit(&hint, m.day_next_w, 3, PLAIN, m.small) };
            let extra: Vec<String> = p.doubt.clone();
            let state = if ink == Ink::Blue { "Starts by itself" } else if p.bad() && p.day != Some(h.day) { "Needs somebody" } else if i.has != i.owner && !p.mine && !p.bad() { "With lead" } else { p.state_words() };
            let tall = (title.len() as f32 * m.base * 1.34 + if extra.is_empty() { 0. } else { 2. * m.small * 1.34 }).max((step.len() + hint.len()) as f32 * m.small * 1.34 + if hint.is_empty() || step.is_empty() { 0. } else { 4. }) + 12.;
            s.rows.push(RoadRow {
                kind: 5, code: format!("pick/{}", p.id).into(), height: tall.max(m.row + if m.compact { 0. } else { 1. }).round(), on, title: title.join("\n").into(), note: text.fit(&extra.join(" · "), m.day_title_w - 22., 2, PLAIN, m.small).join("\n").into(), tip: p.tip(self.clock.today()).into(), tint: self.map.tint(&p.project), project: p.project.as_str().into(), owner: p.owner.as_str().into(),
                how: state.into(), how_icon: icon.into(), how_ink: ink, when: t.map_or("No time".into(), clock_text).into(), when_ink: if p.bad() && p.day == Some(h.day) { Ink::Bad } else { Ink::Mut }, next: step.join("\n").into(), hint: hint.join("\n").into(), chat, private: p.shows != Shows::All, ..Default::default()
            });
            if on { s.rows.push(RoadRow { kind: 4, code: p.id.as_str().into(), ..Default::default() }) }
        }
    }

    fn event(&self, p: &Plan, day: NaiveDate) -> RoadEvent {
        let (icon, ink) = p.mark(Some(day));
        let icon = if icon == "timer" { if p.auto { "clock-3" } else { "mouse-pointer-click" } } else { icon };
        RoadEvent { code: format!("on/{day}/{}", p.id).into(), tip: p.tip(self.clock.today()).into(), icon: icon.into(), ink, bold: matches!(ink, Ink::Gold | Ink::Bad), ..Default::default() }
    }
    fn more(n: usize, day: NaiveDate) -> RoadEvent { RoadEvent { code: format!("day/{day}").into(), text: format!("+{n} more").into(), tip: format!("Show all on {}", long(day)).into(), ink: Ink::Mut, ..Default::default() } }

    fn month(&self, h: &Here, found: &[&Plan], m: &RoadSizes, text: &mut Widths, s: &mut Shown) {
        let today = self.clock.today();
        let start = sunday(h.month());
        let weeks = ((after_month(h.day) - start).num_days() as usize).div_ceil(7);
        let on = self.on(found, start, next(start, weeks as i64 * 7 - 1));
        let (tall, wide) = ((m.grid - m.bar - m.week_head) / weeks as f32, m.main / 7.);
        let (num, each) = if m.compact { (24., 18.) } else if m.small >= 15. { (38., 27.) } else { (34., 23.) };
        let two = m.small * 2.3 + 5.;
        let room = (((tall - num - 2.) / each) as usize).max(1);
        // Parked items keep the day they had, so a day can have some that Upcoming leaves out.
        let mut set_aside: HashMap<NaiveDate, usize> = HashMap::new();
        if h.view == UPCOMING && !h.narrowed() { for p in self.plans.iter().filter(|p| h.scope.includes(p) && p.state == State::Parked) { if let Some(d) = p.day { *set_aside.entry(d).or_default() += 1 } } }
        for i in 0..weeks * 7 {
            let d = next(start, i as i64);
            let (x, y) = ((i % 7) as f32 * wide, (i / 7) as f32 * tall);
            let items = on.get(&d).map(|v| &v[..]).unwrap_or_default();
            let outside = d.month() != h.day.month();
            s.days.push(RoadCell { code: format!("day/{d}").into(), text: if outside { d.format("%-d %b").to_string() } else { d.day().to_string() }.into(), tip: format!("{} · {}", long(d), many(items.len(), "item")).into(), x, y, w: wide, h: tall, today: d == today, chosen: d == h.day, outside, late: false });
            let parked = set_aside.get(&d).copied().unwrap_or(0);
            let room = room.saturating_sub((parked > 0 && room > 1) as usize).max(1);
            let head = if items.len() > room { room - 1 } else { items.len() };
            let space = if m.compact { wide - 14. - m.small * 1.08 } else { wide - 25. - m.small * 1.08 };
            let mut v: Vec<(RoadEvent, usize)> = items[..head].iter().map(|(k, _)| { let mut e = self.event(found[*k], d); let t = text.fit(&found[*k].title, space, if m.compact { 1 } else { 2 }, if e.bold { BOLD } else { PLAIN }, m.small); e.h = if t.len() > 1 { two } else { each }; e.text = t.join("\n").into(); (e, *k) }).collect();
            let extra = (items.len() > head) as usize + (parked > 0 && (room > 1 || items.is_empty())) as usize;
            // From the bottom up, titles give back their second line until everything fits.
            let mut used = v.iter().map(|e| e.0.h).sum::<f32>() + extra as f32 * each;
            for (e, k) in v.iter_mut().rev() {
                if used <= tall - num - 1. { break }
                if e.h <= each { continue }
                e.text = text.fit(&found[*k].title, space, 1, if e.bold { BOLD } else { PLAIN }, m.small).concat().into();
                used -= e.h - each;
                e.h = each;
            }
            let mut events: Vec<RoadEvent> = v.into_iter().map(|e| e.0).collect();
            if items.len() > head { let mut e = Board::more(items.len() - head, d); if head == 0 { e.text = many(items.len(), "item").into() } e.h = each; events.push(e) }
            if parked > 0 && (room > 1 || items.is_empty()) { events.push(RoadEvent { code: "view/Parked".into(), text: format!("{parked} parked").into(), tip: "Open parked projects".into(), icon: "archive".into(), ink: Ink::Dim, h: each, ..Default::default() }) }
            let mut top = y + num;
            for mut e in events { e.x = x + 4.; e.w = wide - 9.; e.y = top; top += e.h; s.events.push(e) }
        }
        s.table = tall * weeks as f32;
    }

    fn detail(&self, p: &Plan, i: &Item, calendar: bool) -> Detail {
        let today = self.clock.today();
        let part = |head: &str, text: &str| RoadPart { head: head.into(), text: text.into() };
        let all = p.shows == Shows::All;
        let mut d = Detail { title: p.title.as_str().into(), tint: self.map.tint(&p.project), private: !all, chat_shown: !(calendar && !only_a_list(UPCOMING)), ..Default::default() };
        d.when = match (p.day, p.time) { (Some(d), Some(t)) => format!("{} · {}", long(d), clock_text(t)), (Some(d), None) => long(d), _ => { let mut c = p.instead.chars(); c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect()) } }.into();
        let (how, icon, ink) = p.how();
        (d.how, d.how_icon, d.how_ink) = (how.into(), icon.into(), ink);
        if !all { return d }
        let (chat, hint) = self.chat(i);
        (d.chat, d.hint) = (chat, hint.into());
        if let Some(q) = &i.question { d.left.push(part("Question", q)) }
        if let Some(n) = &i.next_step { d.left.push(part("Next step", n)) }
        let note = if p.bad() { p.note.clone() } else { String::new() };
        if !note.is_empty() { d.right.push(part(if p.failed() { "Failed" } else { p.label.as_deref().unwrap_or("Missed") }, &note)) }
        if all {
            if let Some(w) = i.why.as_ref().filter(|_| !(p.label.is_some() && p.missed())) { d.right.push(part(match p.state { _ if p.label.is_some() => "What happened", State::Parked => "Why it’s parked", State::NeedsDate => "Why there’s no date", State::Off => "Why it’s off", _ if p.day.is_none() && i.repeat.is_none() => "Why there’s no date", _ => "Why this date" }, w)) }
            d.moves = i.earlier.iter().map(|m| part(&format!("{} → {}", short(m.from.day, today), short(m.to.day, today)), &m.why.as_deref().map_or("No reason was written.".into(), full_stop))).collect();
        }
        if let Some(s) = &i.last_skip {
            let when = s.time.as_deref().map_or(String::new(), |t| format!(" at {t}"));
            let more = if s.times > 1 { format!("Skipped {} times that the list has seen.", s.times) } else { String::new() };
            d.right.push(part(&format!("Skipped on {}{when}", s.day.format("%-d %B")), &[s.why.as_deref().filter(|_| all).map(full_stop).unwrap_or_default(), more].iter().filter(|t| !t.is_empty()).cloned().collect::<Vec<_>>().join(" ")));
        }
        if i.has != i.owner { d.passed = format!("The third move passed this from {} to {}.", the(&i.owner, &self.list), the(&i.has, &self.list)).into() }
        d.facts.push(part("Owner", &p.owner));
        d.facts.push(part("Project", &p.project));
        if all && let Some(w) = &i.waits_for {
            d.facts.push(part("Waiting for", &w.what));
            if let Some(w) = &w.watcher { d.facts.push(part("Watching", w)) }
            if let Some(w) = &w.restart { d.facts.push(part("Starts again", w)) }
        }
        if let Some(r) = &i.repeat { d.facts.push(part("Repeats", &r.text)) }
        if let Some(w) = i.due.as_ref().filter(|w| p.failed() && p.day != Some(w.day)) { d.facts.push(part("Next try", &at(w.day, w.time, today))) }
        for w in &i.also_due { d.facts.push(part("Also", &[Some(at(w.day, w.time, today)), w.why.clone().filter(|_| all)].into_iter().flatten().collect::<Vec<_>>().join(" · "))) }
        d.facts.push(part("Date moved", &match i.moves { 0 => "Never".into(), 1 => "Once".into(), n => format!("{n} times") }));
        for u in &p.doubt { d.facts.push(part("Not certain", u)) }
        if i.old { d.facts.push(part("From", "The last good read")) }
        if all && let Some(r) = &i.report { d.report = r.as_str().into() }
        d
    }
}
#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::roadmap::list::tests::{NOW, clock, sample};

    pub fn board() -> Board { Board::new(Arc::new(sample()), clock(NOW), Map::default()) }
    fn day(s: &str) -> NaiveDate { s.parse().unwrap() }
    fn here() -> Here { Here { scope: Scope::All, calendar: false, range: MONTH, ..Here::new(day("2027-01-05")) } }
    fn ids(v: &[&Plan]) -> Vec<String> { v.iter().map(|p| p.id.clone()).collect() }
    /// Every letter half as wide as it's tall, so the tests need no font.
    fn show(b: &Board, h: &mut Here, w: f32, high: f32) -> Shown {
        let mut known = HashMap::new();
        b.show(h, w, high, &mut Widths { known: &mut known, shape: &mut |s, _| s.chars().count() as f32 * 0.5 })
    }

    #[test]
    fn every_item_is_in_the_views_its_state_says() {
        let b = board();
        let today = day("2027-01-05");
        let n = |v| b.plans.iter().filter(|p| p.holds(v, today)).count();
        assert_eq!((n(MISSED), n(FAILED), n(WAITING), n(NO_DATE), n(PARKED)), (4, 3, 4, 1, 2));
        for p in &b.plans {
            let i = b.item(&p.id).unwrap();
            assert_eq!(p.holds(MISSED, today), i.state == State::Missed, "{}", p.id);
            assert_eq!(p.holds(YOU, today), i.mine() && !p.over());
            let somewhere = (0..10).any(|v| p.holds(v, today));
            assert_eq!(somewhere, !p.over(), "{} is in no view", p.id);
            if p.holds(UPCOMING, today) { assert!(p.holds(SOMEBODY, today) != p.holds(ITSELF, today)) }
        }
    }

    #[test]
    fn one_nobody_has_looked_at_is_never_called_missed() {
        let mut l = sample();
        let i = l.items.iter_mut().find(|i| i.id == "windows:PC backup").unwrap();
        i.due.as_mut().unwrap().day = day("2027-01-05");
        i.late_after = Some("2027-01-05T02:15:00Z".into());
        let b = Board::new(Arc::new(l), clock(NOW), Map::default());
        let p = b.plan("windows:PC backup").unwrap();
        assert!(!p.missed() && !p.holds(MISSED, day("2027-01-05")));
        assert_eq!(p.note, "Not checked since 17:20 on 4 Jan");
        assert_eq!(p.how(), ("Starts by itself", "clock-3", Ink::Blue));
    }

    #[test]
    fn a_label_stands_where_the_state_goes_and_one_that_is_gone_stays() {
        let b = board();
        let p = |id: &str| b.plan(id).unwrap();
        assert_eq!((p("schedules:render-pier").how(), p("schedules:render-pier").state_words()), (("Skipped", "circle-alert", Ink::Bad), "Skipped"));
        assert_eq!(p("schedules:render-pier").note, "T3 Code was shut at the time, so it didn't run.");
        assert_eq!(p("schedules:ask-lookout").how(), ("Not read yet", "timer", Ink::Mut));
        let stopped = p("schedules:dock-check");
        assert_eq!((stopped.day, stopped.state_words()), (Some(day("2027-01-04")), "Stopped"), "it stands at the time that went by");
        // One that happens once and was switched off is still to come, and somebody has to start it.
        let once = p("schedules:berth-prices");
        assert_eq!((once.state, once.state_words(), once.how().2), (State::Planned, "Stopped", Ink::Mut));
        assert!(once.holds(SOMEBODY, day("2027-01-05")) && !once.holds(ITSELF, day("2027-01-05")) && !once.holds(MISSED, day("2027-01-05")));
        assert!(b.found(&here()).iter().any(|p| p.id == "reservations:reservation-gone"));
        assert!(p("reservations:reservation-gone").note.ends_with("Gone from its source since 01:35"));
    }

    #[test]
    fn colors_mean_one_thing_each() {
        for p in &board().plans {
            let (_, _, ink) = p.how();
            assert_eq!(ink == Ink::Gold, p.mine && !p.failed() && p.label.is_none(), "{}: amber is for personal tasks", p.id);
            let (_, mark) = p.mark(p.day);
            assert_eq!(mark == Ink::Bad, p.bad(), "{}: red is only for what went wrong", p.id);
            if mark == Ink::Blue { assert!(p.auto) }
        }
    }

    #[test]
    fn missed_is_on_top_and_his_come_first_in_a_day() {
        let b = board();
        let v = b.found(&here());
        assert!(v[..4].iter().all(|p| p.missed()) && v[4..7].iter().all(|p| p.failed()) && !v[7].bad());
        assert_eq!(v.iter().find(|p| !p.bad()).unwrap().id, "finds:dusk-lighting", "personal items first among untimed plans");
        let s = show(&b, &mut here(), 1920., 1040.);
        assert_eq!((s.rows[0].kind, s.rows[0].title.as_str(), s.rows[0].when_ink), (0, "Missed", Ink::Bad));
        assert!(s.rows.iter().any(|r| r.title == "Today" && r.note == "Tue 5 Jan"));
    }

    #[test]
    fn what_repeats_within_the_day_has_words_for_a_date_and_no_place_on_the_calendar() {
        let b = board();
        let p = b.plan("windows:Health watch").unwrap();
        assert_eq!((p.day, p.stamp(day("2027-01-05")).as_str(), heading(p, day("2027-01-05"))), (None, "Every 15 minutes", "Repeats"));
        assert_eq!(p.days(day("2020-01-01"), day("2030-01-01")).count(), 0);
    }

    #[test]
    fn what_repeats_is_on_each_of_its_days() {
        let b = board();
        let on = |id: &str| b.plan(id).unwrap().days(day("2027-01-03"), day("2027-01-31")).collect::<Vec<_>>();
        assert_eq!(on("schedules:daily-reading").len(), 26, "from the 6th to the 31st");
        let weekly = on("windows:Weekly copy");
        assert!(weekly.iter().filter(|d| d.0 >= day("2027-01-10")).map(|d| d.0).eq(["2027-01-10", "2027-01-17", "2027-01-24", "2027-01-31"].map(day)), "{weekly:?}");
        // Red on the day it failed, and blue on the days it's still to come.
        let p = b.plan("windows:Weekly copy").unwrap();
        assert_eq!(p.mark(p.day).1, Ink::Bad);
        assert_eq!(p.mark(Some(day("2027-01-17"))).1, Ink::Blue);
        assert_eq!(on("finds:slow-disk").len(), 2);
    }

    #[test]
    fn off_and_done_are_in_no_list() {
        let b = board();
        let off = b.found(&Here { view: OFF, ..here() });
        assert!(off.len() == 2 && off.iter().all(|p| p.state == State::Off && p.how() == ("Switched off", "clock-3", Ink::Mut)), "but what's off can be opened");
        assert_eq!(show(&b, &mut Here { view: OFF, calendar: true, ..here() }, 1920., 1040.).rows.iter().filter(|r| r.kind == 1).count(), 2);
        for v in 0..OFF { assert!(b.found(&Here { view: v, ..here() }).iter().all(|p| !matches!(p.state, State::Off | State::Done))) }
        assert!(b.found(&Here { query: "label widths".into(), ..here() }).is_empty());
    }

    #[test]
    fn a_turn_that_was_skipped_is_still_told_after_it_ran_again() {
        let b = board();
        let s = show(&b, &mut Here { open: Some("schedules:daily-reading".into()), ..here() }, 1920., 1040.);
        let told = s.detail.right.iter().find(|p| p.head == "Skipped on 3 January at 10:20").unwrap();
        assert_eq!(told.text, "T3 Code was shut at the time, so it didn't run. Skipped 2 times that the list has seen.");
    }

    #[test]
    fn a_private_item_shows_its_name_and_nothing_more() {
        let mut l = sample();
        let i = l.items.iter_mut().find(|i| i.id == "finds:private-one").unwrap();
        i.has = "SECRET owner".into();
        i.project = "SECRET project".into();
        i.report = Some("SECRET report".into());
        (i.question, i.why, i.next_step) = (Some("SECRET question".into()), Some("SECRET why".into()), Some("SECRET step".into()));
        let b = Board::new(Arc::new(l), clock(NOW), Map::default());
        let p = b.plan("finds:private-one").unwrap();
        assert_eq!(p.shows, Shows::Name);
        assert!(b.visible_item("finds:private-one").is_none());
        assert!(b.found(&Here { query: "secret".into(), ..here() }).is_empty(), "a search can't find what isn't shown");
        for calendar in [false, true] {
            let mut h = Here { open: Some("finds:private-one".into()), calendar, range: DAY, day: day("2027-01-08"), ..here() };
            let s = show(&b, &mut h, 1920., 1040.);
            assert!(s.detail.private && !format!("{:?} {:?}", s.detail, s.rows).contains("SECRET"));
        }
    }

    #[test]
    fn a_name_the_map_keeps_to_itself_is_kept_here_too() {
        let l = sample();
        let chat = l.items.iter().find(|i| i.id == "schedules:night-render").unwrap().chat.clone().unwrap().id;
        let title = l.items.iter().find(|i| i.id == "schedules:night-render").unwrap().title.clone();
        let l = Arc::new(l);
        let incomplete = Board::new(l.clone(), clock(NOW), Map { incomplete: true, ..Default::default() });
        assert_eq!(incomplete.plan("schedules:night-render").unwrap().title, PRIVATE);
        assert!(incomplete.visible_item("schedules:night-render").is_none());
        let b = Board::new(l.clone(), clock(NOW), Map { chats: HashMap::from([(chat, (1, true))]), ..Default::default() });
        assert!(b.visible_item("schedules:night-render").is_none());
        assert!(b.chat(b.item("schedules:night-render").unwrap()).0.is_empty());
        assert_eq!(b.plan("schedules:night-render").unwrap().title, PRIVATE);
        for calendar in [false, true] { for range in [MONTH, WEEK, DAY, AGENDA] {
            let s = show(&b, &mut Here { open: Some("schedules:night-render".into()), calendar, range, ..here() }, 1920., 1040.);
            assert!(!format!("{:?} {:?} {:?} {:?}", s.rows, s.events, s.detail, s.days).contains(&title));
        } }
        assert!(b.found(&Here { query: title, ..here() }).is_empty());
        // When the map couldn't check what's private, nothing here has a name either.
        let b = Board::new(l, clock(NOW), Map { held: true, ..Default::default() });
        assert!(b.plans.iter().all(|p| p.title == PRIVATE && p.shows == Shows::Nothing));
    }

    #[test]
    fn a_local_plan_appears_in_mine_and_respects_hidden_names() {
        let raw = include_str!("README.md").split_once("```json").unwrap().1.split_once("```").unwrap().0;
        let list = Arc::new(list::parse(raw.as_bytes()).unwrap());
        assert_eq!((list.items.len(), list.unread), (1, 0));
        for held in [false, true] {
            let b = Board::new(list.clone(), clock(NOW), Map { held, ..Default::default() });
            for range in [WEEK, DAY] {
                let mut h = Here { range, ..Here::new(day("2027-01-05")) };
                let s = show(&b, &mut h, 1240., 640.);
                assert_eq!(s.events.len(), 1);
                assert_eq!(s.events[0].time, "14:30");
                assert_eq!(s.events[0].text.as_str(), if held { PRIVATE } else { "Review the first layout" });
                h.query = "Harbor".into();
                assert_eq!(b.found(&h).is_empty(), held);
            }
        }
    }

    #[test]
    fn a_new_calendar_has_dates_before_it_has_plans() {
        let b = Board::new(Default::default(), clock(NOW), Map::default());
        for (range, days) in [(MONTH, 42), (WEEK, 7), (DAY, 1)] {
            let mut h = Here { range, ..Here::new(day("2027-01-05")) };
            let s = show(&b, &mut h, 1240., 640.);
            assert!(s.can_calendar && s.none.is_empty() && s.events.is_empty());
            assert_eq!(s.days.len(), days);
            assert!(s.days.iter().any(|d| d.today));
        }
    }

    #[test]
    fn scope_separates_attendance_from_responsibility_and_filters_counts() {
        let mut l = sample();
        let h = Here::new(day("2027-01-05"));
        assert!(h.calendar && h.range == WEEK && h.scope == Scope::Mine);
        let mut row = l.items.iter().find(|i| i.id == "schedules:render-pier").unwrap().clone();
        l.items.clear();
        for (id, owner, has, attending) in [("a","You","Team",false),("b","Team","You",false),("c","Team","Team",true),("d","Team","Team",false)] {
            row.id = id.into(); row.owner = owner.into(); row.has = has.into(); row.for_you = attending; row.meeting = attending;
            l.items.push(row.clone());
        }
        let b = Board::new(Arc::new(l), clock(NOW), Map::default());
        for (scope, count) in [(Scope::Mine,3), (Scope::Team,2), (Scope::All,4)] {
            let mut view = Here { scope, ..h.clone() };
            assert_eq!(b.found(&view).len(), count);
            for height in [640., 1080.] {
                let s = show(&b, &mut view, 1280., height);
                assert_eq!(s.views[0].count.as_str(), count.to_string());
                assert_eq!(s.views[0].y, 0.);
                let last = s.views.last().unwrap();
                assert_eq!(s.views_high, last.y + last.h);
            }
        }
        assert!(!b.plan("c").unwrap().mine);
    }

    #[test]
    fn automatic_jobs_have_a_direct_way_out_of_an_empty_personal_view() {
        let mut h = Here { view: ITSELF, ..Here::new(day("2027-01-05")) };
        let b = board();
        let s = show(&b, &mut h, 1280., 640.);
        assert!(!s.can_calendar);
        if s.rows.is_empty() { assert_eq!(s.none_code, "scope/team") }
        h.scope = Scope::Team;
        assert!(!b.found(&h).is_empty());
    }

    #[test]
    fn day_bars_use_the_clock_and_leave_unknown_ends_unset() {
        let mut l = sample();
        let mut row = l.items.iter().find(|i| i.id == "schedules:render-pier").unwrap().clone();
        l.items.clear();
        row.state = State::Planned;
        row.for_you = true;
        row.meeting = true;
        row.repeat = None;
        row.also_due.clear();
        for (id, start, duration) in [("one","09:30",Some(90)), ("two","10:00",Some(60)), ("three","11:00",None)] {
            row.id = id.into();
            row.duration_minutes = duration;
            row.due = Some(When { day: day("2027-01-05"), time: Some(start.parse().unwrap()), why: None });
            l.items.push(row.clone());
        }
        let b = Board::new(Arc::new(l), clock(NOW), Map::default());
        let s = show(&b, &mut Here { range: DAY, ..Here::new(day("2027-01-05")) },1280.,640.);
        assert_eq!((s.days.len(),s.events.len()), (1,3));
        let e = &s.events;
        assert_eq!(e[0].time, "09:30–11:00");
        assert_eq!(e[2].time, "11:00");
        assert!(e[0].x + e[0].w <= e[1].x && e[2].w > e[1].w);
        assert!((e[0].h - e[1].h * 1.5).abs() < 0.1);
        assert!(e.iter().all(|b| b.bar == 1));
    }

    #[test]
    fn compact_lists_show_the_next_action_without_private_details() {
        let b = board();
        for (w, h) in [(1280., 640.), (1920., 1040.), (2560., 1370.)] {
            let m = sizes(w, h, false, false, UPCOMING);
            assert_eq!(m.row, 32.);
            let s = show(&b, &mut here(), w, h);
            assert!(s.rows.iter().filter(|r| r.private).all(|r| r.next.is_empty()));
            assert!(s.rows.iter().any(|r| r.kind == 1 && !r.next.is_empty() && r.tip.contains(r.next.as_str())));
            for r in s.rows.iter().filter(|r| r.kind == 1) {
                for line in r.extra.lines() {
                    assert!(r.tip.lines().any(|s| s == line), "detail escaped the original privacy filter");
                    assert!(!line.split_whitespace().eq(r.title.split_whitespace()), "visible title repeated");
                    assert!(!line.split_whitespace().eq(r.note.split_whitespace()), "visible note repeated");
                }
            }
            assert!(m.title_w >= 250.);
        }
    }

    #[test]
    fn narrow_day_columns_leave_room_for_the_full_status() {
        for width in [640., 820., 900., 960., 1100., 1280., 1920., 2560.] {
            let m = sizes(width, 460., false, false, UPCOMING);
            assert!(m.day_next_x - m.day_state_x >= 10. * m.small + 8.);
            assert!(m.day_title_w > 75. && m.day_next_w > 75.);
        }
    }

    #[test]
    fn a_week_keeps_late_items_reachable_without_pushing_the_clock_offscreen() {
        let mut l = sample();
        let one = l.items.iter().find(|i| i.id == "schedules:render-pier").unwrap().clone();
        for k in 0..9 { let mut i = one.clone(); i.id = format!("schedules:late-{k}"); i.title = format!("Late one {k}"); l.items.push(i) }
        let b = Board::new(Arc::new(l), clock(NOW), Map::default());
        let s = show(&b, &mut Here { calendar: true, range: WEEK, ..here() }, 1920., 1040.);
        let late_day = b.plan("schedules:late-0").unwrap().day.unwrap();
        assert!(s.hours[0].h <= 90.);
        assert!(s.events.iter().any(|e| e.code == format!("day/{late_day}") && e.text.ends_with(" more")));
        let all = show(&b, &mut Here { calendar: true, range: AGENDA, day: late_day, ..here() }, 1920.,1040.);
        for k in 0..9 { assert!(all.rows.iter().any(|e| e.title.starts_with(&format!("Late one {k}"))), "{k}") }
        assert_eq!((s.hours[0].text.as_str(), s.hours[1].text.as_str(), s.days[0].text.as_str()), ("Late", "No time", "Sun"));
        let eleven = s.hours.iter().find(|h| h.text == "11:00").unwrap();
        assert!((s.now_y - eleven.y - eleven.h * 0.6).abs() < 0.1 && s.today_w > 0.);
        // Another week has no time now.
        let s = show(&b, &mut Here { calendar: true, range: WEEK, day: day("2027-01-20"), ..here() }, 1920., 1040.);
        assert_eq!((s.today_w, s.now_y), (0., 0.));
    }

    #[test]
    fn nothing_on_the_calendar_runs_over_anything_else() {
        let b = board();
        for (w, high) in [(1920., 1040.), (1280., 640.), (2560., 1440.), (1500., 900.)] { for range in [MONTH, WEEK] {
            let s = show(&b, &mut Here { calendar: true, range, ..here() }, w, high);
            for (n, a) in s.events.iter().enumerate() {
                assert!(a.x >= 0. && a.x + a.w <= s.sizes.main + 0.5 && a.y + a.h <= s.table + 0.5, "{w} {range} {a:?}");
                for b in &s.events[n + 1..] { assert!(a.x + a.w <= b.x + 0.1 || b.x + b.w <= a.x + 0.1 || a.y + a.h <= b.y + 0.1 || b.y + b.h <= a.y + 0.1, "{w} {range} {a:?} {b:?}") }
            }
            // Each day accounts for all of its items: shown, or counted.
            let from = if range == MONTH { sunday(day("2027-01-01")) } else { day("2027-01-03") };
            for c in &s.days {
                let d: NaiveDate = c.code.strip_prefix("day/").unwrap().parse().unwrap();
                assert!(d >= from);
                let all = b.found(&here()).iter().filter(|p| p.days(d, d).next().is_some()).count();
                let told: usize = s.events.iter().filter(|e| e.code.starts_with(&format!("on/{d}/"))).count() + s.events.iter().filter(|e| e.code == format!("day/{d}")).map(|e| e.text.trim_start_matches('+').split(' ').next().unwrap().parse::<usize>().unwrap()).sum::<usize>();
                assert_eq!(told, all, "{w} {range} {d}");
            }
        } }
    }

    #[test]
    fn a_long_title_is_cut_between_words() {
        let mut known = HashMap::new();
        let mut w = Widths { known: &mut known, shape: &mut |s, _| s.chars().count() as f32 };
        assert_eq!(w.fit("one two three four five", 13., 2, 0, 1.), ["one two", "three…"]);
        assert_eq!(w.fit("one two", 13., 1, 0, 1.), ["one two"]);
        assert_eq!(w.fit("abcdefghijklmnopqrstuvwxyz", 13., 2, 0, 1.), ["abcdefghi…"]);
    }

    #[test]
    fn every_item_is_on_one_page_of_the_list() {
        let mut l = sample();
        // About as many as there really are, with titles up to 476 characters.
        let many: Vec<Item> = (0..535).map(|k| { let mut i = l.items[k % l.items.len()].clone(); i.id = format!("finds:many-{k}"); i.title = "Look at one more of these ".repeat(1 + k % 18); i }).collect();
        l.items = many;
        let b = Board::new(Arc::new(l), clock(NOW), Map::default());
        for (w, high) in [(1920., 1040.), (1280., 640.), (700., 480.)] {
            let mut h = here();
            let mut seen = vec![];
            loop {
                let s = show(&b, &mut h, w, high);
                assert!(s.rows.iter().map(|r| r.height).sum::<f32>() <= s.sizes.page.max(s.sizes.row + s.sizes.group + 40.), "page {} at {w}", h.page);
                seen.extend(s.rows.iter().filter(|r| r.kind == 1).map(|r| r.code.to_string()));
                if h.page + 1 >= s.of { break }
                h.page += 1;
            }
            assert_eq!(seen, ids(&b.found(&here())).iter().map(|i| format!("pick/{i}")).collect::<Vec<_>>());
        }
    }

    #[test]
    fn a_source_that_was_never_read_is_not_nothing_planned() {
        let mut l = sample();
        l.items.clear();
        l.sources.get_mut("windows").unwrap().last_read = None;
        let s = show(&Board::new(Arc::new(l), clock(NOW), Map::default()), &mut here(), 1920., 1040.);
        assert_eq!(s.none, "Windows tasks not read yet.");
    }
}
