//! What the page says, worked out from the numbers. Nothing here draws or asks Windows anything, so it can be tested with
//! made-up numbers, and a restyle never touches it.

use std::cmp::Ordering;

use super::apps::{self, Kind, T3};
use super::history::{History, Moment, Point};
use super::jobs::{Job, Jobs, how_long, seconds};
use super::warn::Verdict;
use super::{App, AtWork, Key, Part, Process, Snapshot, Use, read, share, size, speed};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Metric {
    #[default]
    Memory,
    Processor,
    Graphics,
    Files,
}

impl Metric {
    pub const ALL: [Metric; 4] = [Metric::Memory, Metric::Processor, Metric::Graphics, Metric::Files];

    /// In MB, percent, MB, and MB a second.
    fn at(self, p: &Point) -> f32 {
        match self {
            Metric::Memory => p.memory as f32,
            Metric::Processor => p.processor,
            Metric::Graphics => p.graphics as f32,
            Metric::Files => p.files,
        }
    }

    fn now(self, u: &Use) -> f32 {
        match self {
            Metric::Memory => u.memory as f32 / MB,
            Metric::Processor => u.processor,
            Metric::Graphics => u.graphics as f32 / MB,
            Metric::Files => u.files as f32 / MB,
        }
    }

    /// Whether this kind can be named as the one that uses the most. Windows always holds a lot of memory and that's no news, but
    /// when it's what keeps the processor or the drives busy, he should hear it. What's shared is nobody's.
    pub fn can_be_the_most(self, kind: Kind) -> bool {
        match kind {
            Kind::Shared => false,
            Kind::Windows => matches!(self, Metric::Processor | Metric::Files),
            _ => true,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Metric::Memory => "Memory",
            Metric::Processor => "Processor",
            Metric::Graphics => "Graphics memory",
            Metric::Files => "Files",
        }
    }

    pub fn say(self, v: f32) -> String {
        match self {
            Metric::Memory | Metric::Graphics => size((v * MB) as u64),
            Metric::Processor => share(v),
            Metric::Files => speed((v * MB) as u64),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    Name,
    #[default]
    Memory,
    Processor,
    Graphics,
    Files,
}

/// How far back the picture goes. A minute is counted in seconds, and the others in minutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Range {
    Minute,
    #[default]
    Hour,
    Day,
}

impl Range {
    pub fn length(self) -> u32 {
        match self {
            Range::Minute | Range::Hour => 60,
            Range::Day => 1440,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Range::Minute => "minute",
            Range::Hour => "hour",
            Range::Day => "day",
        }
    }

    /// What the list calls the change along the little line.
    pub fn past(self) -> String {
        format!("Past {}", self.word())
    }
}

/// What the person has chosen on the page.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ask {
    pub metric: Metric,
    pub range: Range,
    pub sort: Sort,
    /// Smallest first, or Z first.
    pub turned: bool,
    /// Windows and what's shared come after every app, however it's sorted.
    pub windows_last: bool,
    pub find: String,
    /// The app whose details are on the right, by its [`App::id`]. None is the first in the list.
    pub app: Option<String>,
    pub part: Option<(String, Option<Key>)>,
    pub job: Option<String>,
    pub process: Option<Key>,
    /// The numbers about it that only help when something's wrong.
    pub details: bool,
}

impl Ask {
    /// Back to the app itself, from whatever's open inside it.
    pub fn whole_app(&mut self) {
        (self.part, self.job, self.process, self.details) = (None, None, None, false);
    }

    /// One step back.
    pub fn back(&mut self) {
        if !std::mem::take(&mut self.details) && self.process.take().is_none() && self.job.take().is_none() {
            self.part = None;
        }
    }
}

/// One number in a table. The faint ones are nothing at all.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cell {
    pub text: String,
    pub faint: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// The app's [`App::id`].
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub program: Option<String>,
    /// Memory, processor, graphics memory, and files.
    pub cells: [Cell; 4],
    /// Its size next to the largest in the list, from 0 to 1.
    pub bar: f32,
    /// What it was using over the range, as `(place from 0 to 1, height from 0 to 1)`.
    pub line: Vec<(f32, f32)>,
    /// "+2.8 GB", or nothing when it has hardly changed.
    pub change: String,
    pub growing: bool,
}

/// One colour in the picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Band {
    /// The app, or None for all the smaller ones together.
    pub app: Option<String>,
    pub name: String,
    pub kind: Option<Kind>,
    pub now: String,
}

/// The picture: for each moment, where it is from 0 to 1, and what each band was using, lowest band first. A gap is a
/// moment with no bands at all.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Picture {
    pub bands: Vec<Band>,
    pub moments: Vec<(f32, Vec<f32>)>,
    /// The top of the picture, in the same unit as the bands.
    pub top: f32,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Inside {
    Part(String, Option<Key>),
    Job(String),
    Process(Key),
}

/// A row on the right: a part of an app, or one process.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub name: String,
    pub more: String,
    /// Memory, processor, graphics memory, and files.
    pub cells: [Cell; 4],
    pub opens: Option<Inside>,
}

impl Piece {
    /// What's after the name where all of it doesn't fit: how long a job has been going, or a time, and never half a count.
    pub fn short(&self) -> &str {
        match self.more.split(", ").next().unwrap_or_default() {
            _ if self.more.starts_with("opened ") => &self.more,
            first if first.ends_with(" processes") => "",
            first => first,
        }
    }
}

/// The right-hand side.
#[derive(Debug, Clone, PartialEq)]
pub struct Detail {
    pub title: String,
    /// The app it's inside, when it's a part or a process.
    pub under: Option<String>,
    /// The app all of it belongs to, and that app's [`App::id`].
    pub app: String,
    pub id: String,
    /// What's chosen inside the app. None is the app itself.
    pub inside: Option<Inside>,
    pub kind: Kind,
    pub program: Option<String>,
    pub keys: Vec<Key>,
    pub pieces: Vec<Piece>,
    /// What the rows are: "Part", "Process", or "Program".
    pub head: &'static str,
    /// How much it has, and which way that's going.
    pub big: String,
    /// What else there is to say about it.
    pub about: String,
    /// Its share of the processor, for saying how busy it is. None when that isn't said.
    pub busy: Option<f32>,
    /// Why there's nothing to end here. Then there are no buttons for it.
    pub instead: &'static str,
    /// What ending it stops, and how many seconds the button is held. Empty when it can't be ended.
    pub end: (String, u32),
    /// The whole app is chosen, so it can be asked to close as well.
    pub whole: bool,
    pub growing: bool,
    /// One process: its threads, handles, and number.
    pub process: Option<Process>,
    /// What it's using, for one process or a job.
    pub figures: Vec<(String, String)>,
    /// A job: what's known about it, its first process, what to ask before stopping it, and what that stops.
    pub facts: Vec<(String, String)>,
    pub root: Option<Key>,
    pub stop: String,
    pub stops: String,
    /// There are details to open, and whether they're what's shown.
    pub has_details: bool,
    pub details: bool,
    /// The little picture, what's over it, and the number at each end.
    pub line: Vec<(f32, f32)>,
    pub span: String,
    pub then: String,
    pub now: String,
}

impl Detail {
    /// Both are about one thing, whatever it's using or running at the moment.
    pub fn same(&self, other: &Detail) -> bool {
        (&self.id, &self.inside, self.root) == (&other.id, &other.inside, other.root)
    }

    /// The line under the bold one.
    pub fn say(&self) -> String {
        let busy = match self.busy {
            Some(p) if p >= 25.0 => "It's very busy.",
            Some(p) if p >= 5.0 => "It's busy.",
            Some(_) => "It isn't busy right now.",
            None => "",
        };
        [self.about.as_str(), self.instead, busy].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
    }
}

const MB: f32 = 1048576.0;
/// Smaller changes than this are just an app at work.
const CHANGE: f32 = 100.0;
/// How many apps get a colour of their own.
const NAMED: usize = 5;
/// How many of the last readings say how busy an app is. One alone goes up and down every second.
const RECENT: usize = 10;

fn cell(text: String) -> Cell {
    Cell { faint: matches!(text.as_str(), "0" | "0%" | "<1 MB"), text }
}

fn cells(u: &Use) -> [Cell; 4] {
    [cell(size(u.memory)), cell(share(u.processor)), cell(size(u.graphics)), cell(speed(u.files))]
}

fn has(text: &str, find: &str) -> bool {
    text.to_lowercase().contains(find)
}

/// What to look for, or None when nothing's been typed.
fn wanted(ask: &Ask) -> Option<String> {
    let q = ask.find.trim().to_lowercase();
    (!q.is_empty()).then_some(q)
}

fn holds(p: &Process, q: &str) -> bool {
    has(&p.file, q) || has(&p.name, q) || p.key.id.to_string() == q
}

/// An app counts when its own name, a part of it, a file, or a process number matches.
fn found(a: &App, q: &str) -> bool {
    has(&a.name, q) || a.parts.iter().any(|p| has(&p.name, q) || has(&p.note, q) || p.processes.iter().any(|x| holds(x, q)))
}

/// A job that waits, or that's counted somewhere else, is only on the right side of the app its chat is in. Looking for one
/// has to find that app.
fn found_a_job(now: &Snapshot, jobs: &Jobs, a: &App, q: &str) -> bool {
    a.name == T3 && other_jobs(now, jobs, a).iter().any(|p| has(&p.name, q) || has(&p.more, q))
}

/// Every app's place in the range, oldest first, in one pass over the history.
struct Lines {
    /// Where each moment is from 0 to 1.
    places: Vec<f32>,
    /// By the app's place in `History::apps`.
    by_app: Vec<Vec<Option<f32>>>,
}

impl Lines {
    fn new(h: &History, now: u32, length: u32, metric: Metric) -> Lines {
        let from = now.saturating_sub(length);
        // The tray never asks the graphics card, and Windows itself always has something on it. So a minute with nothing
        // is one nobody looked at, and drawing it as none would be wrong.
        let looked = |m: &&Moment| metric != Metric::Graphics || m.apps.iter().any(|(_, p)| p.graphics > 0);
        let moments: Vec<_> = h.moments.iter().filter(|m| m.minute >= from && m.minute <= now).filter(looked).collect();
        let mut by_app = vec![vec![None; moments.len()]; h.apps.len()];
        for (i, m) in moments.iter().enumerate() {
            for (id, p) in &m.apps {
                by_app[*id as usize][i] = Some(metric.at(p));
            }
        }
        Lines { places: moments.iter().map(|m| (m.minute - from) as f32 / length as f32).collect(), by_app }
    }

    fn of(&self, h: &History, app: &str) -> Vec<(f32, f32)> {
        let Some(id) = h.apps.iter().position(|a| a.0 == app) else { return Vec::new() };
        self.places.iter().zip(&self.by_app[id]).filter_map(|(x, v)| Some((*x, (*v)?))).collect()
    }
}

/// From 0 to 1, with a little room at the top.
fn fit(line: Vec<(f32, f32)>) -> Vec<(f32, f32)> {
    if line.len() < 3 {
        return Vec::new(); // a dot says nothing
    }
    let most = line.iter().map(|p| p.1).fold(0.0, f32::max) * 1.15;
    line.into_iter().map(|(x, y)| (x, if most > 0.0 { y / most } else { 0.0 })).collect()
}

/// The left-hand list, in the order that was asked for. The bar, the line, and the change are always about memory, because
/// they're beside it.
pub fn rows(now: &Snapshot, history: &History, at: u32, ask: &Ask, verdict: &Verdict, jobs: &Jobs) -> Vec<Row> {
    let lines = Lines::new(history, at, ask.range.length(), Metric::Memory);
    let q = wanted(ask);
    let mut apps: Vec<&App> = now.apps.iter().filter(|a| q.as_ref().is_none_or(|q| found(a, q) || found_a_job(now, jobs, a, q))).collect();
    apps.sort_by(|a, b| {
        let by = |f: fn(&Use) -> f64| f(&b.using).total_cmp(&f(&a.using));
        let order = match ask.sort {
            Sort::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            Sort::Memory => Ordering::Equal,
            Sort::Processor => by(|u| (u.processor as f64 * 10.0).round()),
            Sort::Graphics => by(|u| u.graphics as f64),
            Sort::Files => by(|u| (u.files >> 10) as f64),
        };
        // Apps that are level keep their places by memory, so a list of zeros doesn't jump about.
        let order = order.then(b.using.memory.cmp(&a.using.memory));
        if ask.turned { order.reverse() } else { order }
    });
    if ask.windows_last {
        apps.sort_by_key(|a| match a.kind {
            Kind::Windows => 1,
            Kind::Shared => 2,
            _ => 0,
        });
    }
    let most = apps.iter().map(|a| Metric::Memory.now(&a.using)).fold(0.0, f32::max);
    let growing = growing(verdict);
    let row = |a: &&App| {
        let value = Metric::Memory.now(&a.using);
        let line = lines.of(history, &a.name);
        let change = match line.first() {
            Some((_, then)) if (value - then).abs() >= CHANGE => {
                format!("{}{}", if value > *then { '+' } else { '\u{2212}' }, Metric::Memory.say((value - then).abs()))
            }
            _ => String::new(),
        };
        Row {
            id: a.id.clone(),
            name: a.name.clone(),
            kind: a.kind,
            program: a.program.clone(),
            cells: cells(&a.using),
            bar: if most > 0.0 { value / most } else { 0.0 },
            line: fit(line),
            change,
            growing: growing == Some(a.name.as_str()),
        }
    };
    apps.iter().map(row).collect()
}

fn growing(v: &Verdict) -> Option<&str> {
    v.growing().map(|(app, _)| app)
}

/// Windows and what's shared are at the bottom because they barely move. Then the smaller apps as one, and then the
/// biggest, with the biggest of all on top.
pub fn picture(now: &Snapshot, history: &History, at: u32, ask: &Ask) -> Picture {
    picture_of(now, history, at, ask, NAMED)
}

/// The same with this many apps named, for a place with less room for the names.
pub fn picture_of(now: &Snapshot, history: &History, at: u32, ask: &Ask, most: usize) -> Picture {
    let lines = Lines::new(history, at, ask.range.length(), ask.metric);
    let kind_of = |name: &str| history.apps.iter().find(|a| a.0 == name).map(|a| a.1);
    let live = |name: &str| now.apps.iter().find(|a| a.name == name).map(|a| ask.metric.now(&a.using));
    let count = lines.places.len().max(1) as f32;
    // An app that was big for half the time and has closed since still belongs in the picture.
    let mut apps: Vec<(usize, f32)> = lines
        .by_app
        .iter()
        .enumerate()
        .filter(|(i, _)| !matches!(history.apps[*i].1, Kind::Windows | Kind::Shared))
        .map(|(i, line)| (i, (line.iter().flatten().sum::<f32>() / count).max(live(&history.apps[i].0).unwrap_or(0.0))))
        .filter(|(_, much)| *much > 0.0)
        .collect();
    apps.sort_by(|a, b| b.1.total_cmp(&a.1));

    let top = match ask.metric {
        Metric::Memory => now.totals.memory as f32 / MB,
        Metric::Processor => 100.0,
        Metric::Graphics => now.totals.card.as_ref().map_or(1.0, |c| c.memory as f32 / MB),
        Metric::Files => {
            let most = (0..lines.places.len()).map(|i| lines.by_app.iter().filter_map(|a| a[i]).sum::<f32>()).fold(0.0, f32::max);
            ((most * 1.3 / 50.0).ceil() * 50.0).max(100.0)
        }
    };
    // One that would be thinner than a line isn't worth a colour or a label.
    let named: Vec<usize> = apps.iter().take(most).filter(|a| a.1 >= top * 0.004).map(|a| a.0).collect();
    let rest: Vec<usize> = apps.iter().map(|a| a.0).filter(|i| !named.contains(i)).collect();

    let mut groups: Vec<(Band, Vec<usize>)> = Vec::new();
    let one = |i: usize| {
        let name = &history.apps[i].0;
        let now = live(name).map_or("Closed".into(), |v| ask.metric.say(v));
        (Band { app: Some(name.clone()), name: name.clone(), kind: kind_of(name), now }, vec![i])
    };
    for kind in [Kind::Shared, Kind::Windows] {
        groups.extend(history.apps.iter().position(|a| a.1 == kind).map(one));
    }
    if !rest.is_empty() {
        let running: Vec<f32> = rest.iter().filter_map(|i| live(&history.apps[*i].0)).collect();
        let name = format!("{} smaller app{}", running.len(), if running.len() == 1 { "" } else { "s" });
        groups.push((Band { app: None, name, kind: None, now: ask.metric.say(running.iter().sum()) }, rest));
    }
    groups.extend(named.iter().rev().map(|i| one(*i)));

    let moments = lines.places.iter().enumerate().map(|(m, x)| {
        let of = |ids: &Vec<usize>| ids.iter().filter_map(|i| lines.by_app[*i][m]).sum();
        (*x, groups.iter().map(|g| of(&g.1)).collect())
    });
    let moments = moments.collect();
    // A band that has been nothing the whole time is only a name taking up room.
    let mut picture = Picture { bands: groups.into_iter().map(|g| g.0).collect(), moments, top, note: note(now, ask.metric, top) };
    for b in (0..picture.bands.len()).rev() {
        if picture.moments.iter().all(|m: &(f32, Vec<f32>)| m.1[b] <= 0.0) {
            picture.bands.remove(b);
            picture.moments.iter_mut().for_each(|m| {
                m.1.remove(b);
            });
        }
    }
    picture
}

fn note(now: &Snapshot, metric: Metric, top: f32) -> String {
    let t = &now.totals;
    let gb = |b: u64| b as f64 / (1u64 << 30) as f64;
    match (metric, &t.card) {
        (Metric::Memory, _) => format!("{:.1} GB total, {} free", gb(t.memory), size(t.memory.saturating_sub(t.memory_used))),
        (Metric::Processor, _) => "100%".into(),
        (Metric::Graphics, Some(c)) => format!("{:.1} GB on the card. Working {}%, {}°C. Since you opened this page", gb(c.memory), c.busy, c.celsius),
        (Metric::Graphics, None) => "Windows didn't say what the graphics card is doing".into(),
        (Metric::Files, _) => {
            let mut text = format!("Top is {top:.0} MB/s");
            for (i, d) in read::space().iter().enumerate() {
                text += &format!("{} {}: {:.0} of {:.0} GB free", if i == 0 { "." } else { "," }, d.letter.trim_end_matches([':', '\\']), gb(d.free), gb(d.size));
            }
            text
        }
    }
}

/// The sentence at the top: what's wrong, or what's using the most of whatever the picture shows.
pub fn sentence(now: &Snapshot, metric: Metric, verdict: &Verdict) -> String {
    let t = &now.totals;
    if verdict.is_bad() || metric == Metric::Memory {
        return verdict.to_string();
    }
    let most = now.apps.iter().filter(|a| metric.can_be_the_most(a.kind)).max_by(|a, b| metric.now(&a.using).total_cmp(&metric.now(&b.using)));
    let start = match (metric, &t.card) {
        (Metric::Processor, _) => format!("Processor at {}", share(t.processor)),
        (Metric::Graphics, Some(c)) => format!("{:.1} of {:.1} GB in use", c.used as f32 / MB / 1024.0, c.memory as f32 / MB / 1024.0),
        (Metric::Graphics, None) => "Rocker can’t read the graphics card right now".into(),
        _ => format!("{} read and written", speed(t.files)),
    };
    match most.map(|a| (a, metric.now(&a.using))) {
        Some((a, v)) if v > 0.05 => {
            // Something it doesn't name, such as what every app shares, can have more.
            let most = if now.apps.iter().all(|o| metric.now(&o.using) <= v) { "the most, " } else { "" };
            format!("{start}. {} is using {most}{}{}.", a.name, metric.say(v), mainly(a, metric))
        }
        _ => format!("{start}."),
    }
}

/// Which part of Windows it is, when one of them is more than half of it. An app's own name already says enough.
fn mainly(app: &App, metric: Metric) -> String {
    let most = app.parts.iter().max_by(|a, b| metric.now(&a.using).total_cmp(&metric.now(&b.using)));
    match most.filter(|p| app.kind == Kind::Windows && metric.now(&p.using) * 2.0 > metric.now(&app.using)) {
        Some(p) => format!(", mainly {}", inside_a_sentence(&p.name)),
        None => String::new(),
    }
}

/// What the four tabs say beside their names.
pub fn tabs(now: &Snapshot) -> [String; 4] {
    let t = &now.totals;
    let card = t.card.as_ref().map_or(String::new(), |c| format!("{}%", c.busy));
    [size(t.memory_used), share(t.processor), card, speed(t.files)]
}

/// Apps a person would call an app, so Windows and leftovers don't count.
pub fn how_many(now: &Snapshot, ask: &Ask, jobs: &Jobs) -> usize {
    let q = wanted(ask);
    let counts = |a: &&App| matches!(a.kind, Kind::App | Kind::Agents | Kind::Own) && q.as_ref().is_none_or(|q| found(a, q) || found_a_job(now, jobs, a, q));
    now.apps.iter().filter(counts).count()
}

pub fn network(now: &Snapshot) -> String {
    let mbps = |b: u64| {
        let m = b as f64 * 8.0 / 1e6;
        if m >= 10.0 { format!("{m:.0}") } else { format!("{m:.1}") }
    };
    format!("Network {} Mbps down, {} up", mbps(now.totals.down), mbps(now.totals.up))
}

fn counted(n: usize) -> String {
    if n == 1 { "1 process".into() } else { format!("{n} processes") }
}

/// What it's called, or its file's name when nothing says more. An app's own name says nothing here, because it's over the list.
fn called<'a>(p: &'a Process, app: &str) -> &'a str {
    let name = p.name.split(": ").next().unwrap_or_default();
    if name.is_empty() || name == app { &p.file } else { name }
}

/// What Windows says a service does, when its name doesn't.
fn does(p: &Process) -> &str {
    p.name.split_once(": ").map_or("", |(_, does)| does)
}

/// The file's name after a plain one, for whoever knows it by that. Every service has the same file, so that says nothing.
fn file_after<'a>(p: &'a Process, app: &str) -> &'a str {
    if called(p, app) == p.file || p.file.eq_ignore_ascii_case("svchost.exe") { does(p) } else { &p.file }
}

fn all_one_file(processes: &[Process]) -> bool {
    processes.len() > 1 && processes.iter().all(|p| p.file == processes[0].file)
}

/// One row for each process. Its name tells them apart until they all have the same one, and then it's when they opened.
fn pieces_of(processes: &[Process], app: &str, looking: bool) -> Vec<Piece> {
    let mut list: Vec<&Process> = processes.iter().collect();
    list.sort_by_key(|p| std::cmp::Reverse(p.using.memory));
    let named = |p: &Process| list.iter().filter(|o| called(o, app) == called(p, app)).count();
    let same = processes.len() > 1 && named(&processes[0]) == processes.len();
    // Windows counts tenths of a microsecond.
    let twins = |p: &Process, every: i64| list.iter().filter(|o| called(o, app) == called(p, app) && o.key.born / every == p.key.born / every).count() > 1;
    let piece = |p: &&Process| {
        let number = format!("process ID {}", p.key.id);
        let opened = || read::opened(p.key.born, twins(p, 600_000_000));
        let (name, more) = match () {
            _ if looking => (called(p, app).into(), joined(&[file_after(p, app), &number])),
            _ if same => (format!("Opened {}", opened()), if twins(p, 10_000_000) { number } else { String::new() }),
            _ if named(p) > 1 => (called(p, app).into(), joined(&[&format!("opened {}", opened()), if twins(p, 10_000_000) { &number } else { "" }])),
            _ => (called(p, app).into(), file_after(p, app).into()),
        };
        Piece { name, more, cells: cells(&p.using), opens: Some(Inside::Process(p.key)) }
    };
    list.iter().map(piece).collect()
}

/// How long ago a process started, counting from now.
fn since(born: i64) -> String {
    let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs() as i64);
    how_long(now - seconds(born))
}

fn joined(words: &[&str]) -> String {
    words.iter().filter(|w| !w.is_empty()).copied().collect::<Vec<_>>().join(", ")
}

/// No two rows say the same thing, so each can be told from the others by ear.
fn tell_apart(pieces: &mut [Piece], parts: &[Part]) {
    let said: Vec<(String, String)> = pieces.iter().map(|p| (p.name.clone(), p.more.clone())).collect();
    for (i, p) in pieces.iter_mut().enumerate().filter(|(i, _)| said.iter().filter(|s| **s == said[*i]).count() > 1) {
        let first = parts.iter().find(|x| match &p.opens {
            Some(Inside::Part(name, chat)) => (&x.name, &x.chat) == (name, chat),
            Some(Inside::Job(id)) => x.job.as_ref() == Some(id),
            Some(Inside::Process(key)) => x.processes.iter().any(|x| x.key == *key),
            None => false,
        });
        let key = if let Some(Inside::Process(key)) = &p.opens { Some(*key) } else { first.and_then(|x| x.chat.or(x.processes.first().map(|x| x.key))) };
        let number = key.map_or_else(|| format!("number {}", i + 1), |k| format!("process ID {}", k.id));
        p.more = joined(&[&said[i].1, &number]);
    }
}

fn part_piece(p: &Part, all: &[Part]) -> Piece {
    let twin = p.chat.is_some() && all.iter().filter(|o| o.name == p.name).count() > 1;
    let more = match (&p.job, p.chat) {
        (Some(_), Some(root)) => joined(&[&since(root.born), &p.note]),
        // Two chats in one folder have the same name until something says what they're about.
        (_, Some(root)) if twin => joined(&[&p.note, &format!("opened {}", read::opened(root.born, false))]),
        _ if !p.note.is_empty() => p.note.clone(),
        _ if p.using.processes > 1 => counted(p.using.processes as usize),
        _ => String::new(),
    };
    let opens = match &p.processes[..] {
        [] => None,
        _ if p.job.is_some() => p.job.clone().map(Inside::Job),
        [one] => Some(Inside::Process(one.key)),
        _ => Some(Inside::Part(p.name.clone(), p.chat)),
    };
    Piece { name: p.name.clone(), more, cells: cells(&p.using), opens }
}

fn instead(kind: Kind, whole: bool) -> &'static str {
    match kind {
        Kind::Shared => "Windows can't pin this on one app. It goes down as apps close.",
        Kind::Windows if whole => "Windows needs all of this, so it can't be closed.",
        Kind::Windows => "Windows needs it, so it can't be closed.",
        Kind::Own => "This is the app you're looking at.",
        _ => "",
    }
}

/// The chats' jobs that aren't in the list yet: the ones counted under an app of their own, and then the ones that wait. They
/// come last and say so, because the rows above are what adds up to the app's own total.
fn other_jobs(now: &Snapshot, jobs: &Jobs, app: &App) -> Vec<Piece> {
    let mut list = Vec::new();
    let mut elsewhere: Vec<(&Job, &AtWork)> = jobs
        .jobs
        .iter()
        .filter(|j| j.chat.is_some() && !app.parts.iter().any(|p| p.job.as_ref() == Some(&j.id)))
        .filter_map(|j| Some((j, now.jobs.iter().find(|a| a.id == j.id)?)))
        .collect();
    elsewhere.sort_by_key(|(_, a)| std::cmp::Reverse(a.using.memory));
    for (j, a) in elsewhere {
        let more = joined(&[&since(a.root.born), &j.whose(), &format!("counted under {}", a.app)]);
        list.push(Piece { name: j.name().into(), more, cells: cells(&a.using), opens: Some(Inside::Job(j.id.clone())) });
    }
    let mut waiting: Vec<&Job> = jobs.jobs.iter().filter(|j| j.waits()).collect();
    waiting.sort_by_key(|j| j.place.unwrap_or(u32::MAX));
    for j in waiting {
        let more = joined(&[&format!("waiting {}", j.seconds.map_or(String::new(), |s| how_long(s as i64))), &j.whose()]);
        list.push(Piece { name: j.name().into(), more, cells: Default::default(), opens: Some(Inside::Job(j.id.clone())) });
    }
    list
}

/// None once the job has finished, so the page goes back to the app.
fn job_detail(now: &Snapshot, jobs: &Jobs, id: &str, base: &Detail) -> Option<Detail> {
    let job = jobs.job(id)?;
    let here = now.jobs.iter().find(|a| job.runs() && a.id == id);
    if !job.waits() && here.is_none() {
        return None;
    }
    let gb = |g: f64| format!("{g:.1} GB");
    let asked = job.asked_gb.map(|g| match job.over_gb.filter(|o| *o >= 0.05) {
        Some(over) => format!("{}, and it's {} over", gb(g), gb(over)),
        None => gb(g),
    });
    // The Jobs page's own words. A reason it doesn't know stays as the queue put it, because there are no queue details here.
    let because = job.waiting_for.clone().map(|raw| Some(job.plain_wait()).filter(|t| !t.ends_with("See Queue details.")).unwrap_or(raw));
    // One that waits says why, and one that runs keeps the rest behind Details.
    let facts = match here {
        None => vec![
            ("Waiting", job.seconds.map(|s| how_long(s as i64))),
            ("Because", because),
            // The same amount and words as the Jobs page: what it will hold, or what it asked for when that's all there is.
            ("Asks for", job.reserved_ram_gb.or(job.asked_gb).map(gb)),
        ],
        Some(a) => vec![
            ("Chat", job.title().map(String::from)),
            ("Project", job.project().map(String::from)),
            ("Started", Some(read::when(a.root.born))),
            ("Asked for", asked),
            ("Committed", job.commit_gb.filter(|g| g.is_finite() && *g >= 0.0).map(gb)),
            ("Process ID", Some(a.root.id.to_string())),
        ],
    };
    let facts = facts.into_iter().filter_map(|(n, v)| Some((n.to_string(), v?))).collect();
    let big = match (here.map(|a| a.using.memory), job.asked_gb.filter(|g| *g > 0.0)) {
        (None, _) => job.position().map_or("Waiting".into(), |p| format!("Waiting, place {p} in line")),
        (Some(m), None) => format!("Memory {}", size(m)),
        (Some(m), Some(g)) => match m as f64 / (1u64 << 30) as f64 - g {
            over if over >= 0.05 => format!("Memory {}, {} more than it asked for", size(m), gb(over)),
            _ => format!("Memory {} of the {} it asked for", size(m), gb(g)),
        },
    };
    let mut about = match (job.title(), job.project()) {
        (Some(t), Some(p)) => format!("A job for the chat \u{201C}{t}\u{201D} in {p}."),
        (Some(t), None) => format!("A job for the chat \u{201C}{t}\u{201D}."),
        (None, Some(p)) => format!("A job in {p}."),
        (None, None) => String::new(),
    };
    if let Some(a) = here {
        let long = since(a.root.born);
        about += &if job.paused() { format!(" It's paused, and it started {long} ago.") } else { format!(" It's been running for {long}.") };
    }
    let n = here.map_or(0, |a| a.processes.len());
    let root = here.map(|a| a.root).filter(|key| Some(*key) == job.verified_root());
    let whose = job.title().map_or(String::new(), |t| format!(" for \u{201C}{t}\u{201D}"));
    let stop = format!("Stop {}{whose}?", job.name());
    let stops = format!("{} {}{}.", if n == 1 { "1 program".into() } else { format!("{n} programs") }, if n == 1 { "ends" } else { "end" }, if job.chat.is_some() { ", and the chat stays open" } else { "" });
    Some(Detail {
        title: job.name().into(),
        inside: Some(Inside::Job(id.into())),
        under: Some(base.title.clone()),
        // A job's own program isn't the app's, so there's no folder to open.
        program: None,
        keys: here.map(|a| a.processes.iter().map(|p| p.key).collect()).unwrap_or_default(),
        pieces: here.map(|a| pieces_of(&a.processes, "", false)).unwrap_or_default(),
        head: "Program",
        big,
        about: about.trim_start().into(),
        busy: None,
        figures: here.map(|a| figures(&a.using, false)).unwrap_or_default(),
        has_details: here.is_some(),
        stops,
        instead: if job.waits() { "It hasn't started, so there's nothing to stop." }
                else if root.is_none() { "Rocker can't verify which job to stop." } else { "" },
        end: (String::new(), 1),
        whole: false,
        facts,
        root,
        stop: if root.is_some() { stop } else { String::new() },
        ..base.clone()
    })
}

/// Everything that was open at one moment on the picture.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Then {
    /// The one that's nearest to where he clicked, in the picture's own unit.
    pub at: u32,
    /// What stood out, and the app that did.
    pub says: String,
    pub top: Option<String>,
    /// The one it's sorted by. Nothing keeps the graphics card's past, so that's memory.
    pub sort: Sort,
    pub rows: Vec<ThenRow>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ThenRow {
    pub name: String,
    pub kind: Kind,
    /// Memory, processor, and files.
    pub cells: [Cell; 3],
}

/// None once the moment is too old to be in the picture.
pub fn then(history: &History, now: u32, range: Range, metric: Metric, at: u32) -> Option<Then> {
    let m = history.moments.iter().find(|m| m.minute == at && m.minute + range.length() >= now)?;
    let (sort, by) = match metric {
        Metric::Processor => (Sort::Processor, metric),
        Metric::Files => (Sort::Files, metric),
        _ => (Sort::Memory, Metric::Memory),
    };
    let mut apps: Vec<_> = m.apps.iter().map(|(id, p)| (&history.apps[*id as usize], p)).collect();
    apps.sort_by(|a, b| by.at(b.1).total_cmp(&by.at(a.1)).then(b.1.memory.cmp(&a.1.memory)));
    let row = |((name, kind), p): (&(String, Kind), &Point)| {
        let say = |m: Metric| cell(m.say(m.at(p)));
        ThenRow { name: name.clone(), kind: *kind, cells: [say(Metric::Memory), say(Metric::Processor), say(Metric::Files)] }
    };
    let used = Metric::Memory.say(m.used as f32);
    // Its parts at that moment aren't kept, so Windows is only called Windows.
    let top = apps.iter().find(|((_, kind), p)| by.can_be_the_most(*kind) && by.at(p) > 0.0);
    let says = match top {
        None => format!("{used} in use."),
        Some(((name, _), p)) => {
            let (has, most) = (by.say(by.at(p)), apps[0].0.0 == *name);
            match sort {
                Sort::Processor if most => format!("{name} was the busiest, with {has} of the processor."),
                Sort::Processor => format!("{name} used {has} of the processor."),
                Sort::Files if most => format!("{name} read and wrote the most, {has}."),
                Sort::Files => format!("{name} read and wrote {has}."),
                _ if p.memory * 2 > m.used => format!("{name} had more than half of the {used} in use."),
                _ if most => format!("{name} had the most, {has} of the {used} in use."),
                _ => format!("{name} had {has} of the {used} in use."),
            }
        }
    };
    Some(Then { at, says, top: top.map(|a| a.0.0.clone()), sort, rows: apps.into_iter().map(row).collect() })
}

/// The same moment beside now: the sentence with what has become of the one that stood out, and what each app has today.
pub fn since_then(then: &Then, now: &Snapshot) -> (String, Vec<Cell>) {
    let has = |name: &str| now.apps.iter().find(|a| a.name == name).map(|a| size(a.using.memory));
    let after = match then.top.as_deref().map(has) {
        Some(None) => " It's closed now.".into(),
        Some(Some(m)) if then.sort == Sort::Memory => format!(" It has {m} now."),
        _ => String::new(),
    };
    let closed = || Cell { text: "Closed".into(), faint: true };
    (format!("{}{after}", then.says), then.rows.iter().map(|r| has(&r.name).map_or_else(closed, cell)).collect())
}

/// The moment this many steps from another, for the arrow keys. A gap where the PC was off is one step.
pub fn step(history: &History, now: u32, range: Range, from: Option<u32>, by: i32) -> Option<u32> {
    let mut all = history.moments.iter().map(|m| m.minute).filter(|m| *m + range.length() >= now && *m <= now);
    // An hour or a minute goes one by one, and a day a quarter of an hour at a time.
    let far = by.unsigned_abs() * if range == Range::Day { 15 } else { 1 };
    let Some(from) = from else { return all.next_back() };
    if by < 0 { all.rfind(|m| *m + far <= from).or(Some(from)) } else { all.find(|m| *m >= from + far).or(Some(from)) }
}

/// What ending it does, so it's plain what stops with an app that runs agents.
fn ending(a: &App) -> (String, u32) {
    match a.kind {
        Kind::Agents => {}
        Kind::App => return (LOST.into(), 1),
        Kind::Left => return ("A chat may still be waiting on one of these".into(), 1),
        _ => return (String::new(), 1),
    }
    let chats = a.parts.iter().filter(|p| p.chat.is_some() && p.job.is_none()).count();
    let codex = a.parts.iter().any(|p| p.name.starts_with("Codex"));
    let claude = match chats {
        0 => String::new(),
        1 => "1 Claude chat".into(),
        n => format!("{n} Claude chats"),
    };
    let what = match (claude.is_empty(), codex) {
        (true, false) => return (LOST.into(), 1),
        (true, true) => "Codex".into(),
        (false, true) => format!("{claude} and Codex"),
        (false, false) => claude,
    };
    (format!("Stops {what}"), 3)
}

const LOST: &str = "You'll lose unsaved work";

/// What ending a part of an app does. Nothing when it can't be ended.
fn ending_part(app: &App, part: Option<&Part>, what: &str, processes: usize) -> (String, u32) {
    // A browser's other parts can't go on without its main one.
    let main = part.filter(|p| p.name == apps::itself(&app.name) && apps::ends_with_its_main(&app.parts));
    let says = match app.kind {
        Kind::Left => "A chat may still be waiting on it".into(),
        k if k.can_end() && main.is_some_and(|p| p.processes.len() == processes) => format!("Ends all of {}. Unsaved work is lost", app.name),
        k if k.can_end() && main.is_some() => "Ends this one and everything it opened. Unsaved work is lost".into(),
        k if k.can_end() => format!("Ends {what}, not the rest of {}. Unsaved work is lost", app.name),
        _ => String::new(),
    };
    (says, 1)
}

fn figures(u: &Use, memory: bool) -> Vec<(String, String)> {
    let all = [Metric::Memory, Metric::Processor, Metric::Graphics, Metric::Files];
    all.into_iter().filter(|m| memory || *m != Metric::Memory).map(|m| (m.name().into(), m.say(m.now(u)))).collect()
}

/// "Memory 430 MB, 19% of what Firefox has"
fn of_all(u: &Use, all: &Use, name: &str) -> String {
    match u.memory as f32 * 100.0 / all.memory.max(1) as f32 {
        p if p < 1.0 => format!("Memory {}, under 1% of what {name} has", size(u.memory)),
        p => format!("Memory {}, {:.0}% of what {name} has", size(u.memory), p.min(100.0)),
    }
}

/// A part's name in the middle of a sentence. Most are somebody's name, and those keep their capital.
fn inside_a_sentence(name: &str) -> String {
    const PLAIN: [&str; 18] = [
        "Command", "Commands", "Compressed", "Desktop,", "Drawing", "Draws", "Helpers", "Internet", "Other", "Pages", "Shells", "Small", "Sound",
        "Tabs", "Timers", "Tools", "Video", "Web",
    ];
    // An app can start with one of these too, so they only count in a name Rocker gave.
    const OURS: [&str; 12] =
        ["Answers", "Lock", "Open", "Permissions", "Printing", "Programs", "Protected", "Search", "Shared", "Sign-in", "The", "Typing"];
    match name.split(' ').next() {
        Some(first) if PLAIN.contains(&first) || OURS.contains(&first) && (apps::named_here(name) || super::LEFT_OVER.contains(&name)) => {
            name[..1].to_lowercase() + &name[1..]
        }
        _ => name.into(),
    }
}

/// What most of an app's memory is, when it has more than one part.
fn mostly(app: &App) -> String {
    match &app.parts[..] {
        [most, _, ..] if app.using.memory > 0 && most.using.memory > 0 => {
            let name = inside_a_sentence(&most.name);
            if most.using.memory * 2 > app.using.memory { format!("Mostly {name}.") } else { format!("The biggest part is {name}.") }
        }
        _ => String::new(),
    }
}

/// The right-hand side: the app that's chosen, a part of it, or one process.
pub fn detail(now: &Snapshot, history: &History, at: u32, ask: &Ask, first: Option<&str>, verdict: &Verdict, jobs: &Jobs) -> Option<Detail> {
    let named = |n: &str| now.apps.iter().find(|a| a.id == n);
    let app = ask.app.as_deref().and_then(named).or_else(|| first.and_then(named))?;
    let chosen = ask.app.as_deref() == Some(&app.id);
    let part = ask.part.as_ref().filter(|_| chosen).and_then(|(n, c)| app.parts.iter().find(|p| p.name == *n && p.chat == *c));
    let process = ask.process.filter(|_| chosen).and_then(|k| {
        let of_jobs = now.jobs.iter().filter(|a| ask.job.as_ref() == Some(&a.id)).flat_map(|a| &a.processes);
        app.parts.iter().flat_map(|p| &p.processes).chain(of_jobs).find(|p| p.key == k)
    });
    let base = Detail {
        title: app.name.clone(),
        under: None,
        app: app.name.clone(),
        id: app.id.clone(),
        inside: None,
        kind: app.kind,
        program: app.program.clone(),
        keys: app.keys(),
        pieces: Vec::new(),
        head: "Part",
        big: String::new(),
        about: String::new(),
        busy: None,
        instead: instead(app.kind, true),
        end: ending(app),
        whole: true,
        growing: false,
        process: None,
        figures: Vec::new(),
        facts: Vec::new(),
        root: None,
        stop: String::new(),
        stops: String::new(),
        has_details: false,
        details: false,
        line: Vec::new(),
        span: String::new(),
        then: String::new(),
        now: String::new(),
    };
    let within = Detail { under: Some(app.name.clone()), whole: false, instead: instead(app.kind, false), ..base.clone() };
    if let Some(p) = process {
        // A job's processes can be counted under another app, so they're compared with the job.
        let job = ask.job.as_ref().and_then(|id| now.jobs.iter().find(|a| a.id == *id)).filter(|a| a.processes.iter().any(|x| x.key == p.key));
        let part = app.parts.iter().find(|x| job.is_none() && x.processes.iter().any(|x| x.key == p.key));
        let (big, about) = match job {
            Some(a) => {
                let name = jobs.job(&a.id).map_or("the job", |j| j.name());
                (of_all(&p.using, &a.using, name), format!("Part of {name}."))
            }
            None => {
                let about = part.filter(|x| x.processes.len() > 1).map_or(String::new(), |x| format!("One of {} in {}.", counted(x.processes.len()), inside_a_sentence(&x.name)));
                let about = if does(p).is_empty() { about } else { format!("{}. {about}", does(p)) };
                (of_all(&p.using, &app.using, &app.name), about.trim_end().into())
            }
        };
        let d = Detail {
            // The only one in its part goes by the part's name, as its row did. The file is with its facts.
            title: part.filter(|x| x.processes.len() == 1 && app.parts.len() > 1).map_or_else(|| called(p, &app.name).into(), |x| x.name.clone()),
            keys: vec![p.key],
            inside: Some(Inside::Process(p.key)),
            big,
            about,
            end: ending_part(app, part, "this one", 1),
            figures: figures(&p.using, false),
            process: Some(p.clone()),
            has_details: true,
            ..within
        };
        return Some(opened_up(d, ask));
    }
    if let Some(d) = ask.job.as_ref().filter(|_| chosen).and_then(|id| job_detail(now, jobs, id, &base)) {
        return Some(opened_up(d, ask));
    }
    if let Some(p) = part {
        let n = p.processes.len();
        let end = ending_part(app, Some(p), &if p.chat.is_some() { "this chat".into() } else { format!("these {n}") }, n);
        let about = match () {
            _ if !p.note.is_empty() => format!("In the project {}, with {}.", p.note, counted(n)),
            _ if p.name == apps::TABS => format!("In {}. Windows doesn't say which tab is which.", counted(n)),
            _ => format!("In {}.", counted(n)),
        };
        return Some(Detail {
            title: p.name.clone(),
            keys: p.processes.iter().map(|x| x.key).collect(),
            inside: Some(Inside::Part(p.name.clone(), p.chat)),
            head: if all_one_file(&p.processes) { "Process" } else { "Program" },
            big: of_all(&p.using, &app.using, &app.name),
            about,
            end,
            pieces: pieces_of(&p.processes, &app.name, false),
            ..within
        });
    }
    let q = wanted(ask).filter(|q| !has(&app.name, q));
    let mut pieces: Vec<Piece> = match (&app.parts[..], &q) {
        // One part is the app itself, so go straight to what's in it.
        ([only], None) if !only.processes.is_empty() && only.job.is_none() => pieces_of(&only.processes, &app.name, false),
        (_, None) => app.parts.iter().map(|p| part_piece(p, &app.parts)).collect(),
        // Found by something inside it, so show what was found.
        (_, Some(q)) => {
            let mut list = Vec::new();
            for p in &app.parts {
                if has(&p.name, q) || has(&p.note, q) {
                    list.push(part_piece(p, &app.parts));
                } else {
                    list.extend(pieces_of(&p.processes.iter().filter(|x| holds(x, q)).cloned().collect::<Vec<_>>(), &app.name, true));
                }
            }
            list
        }
    };
    if app.name == T3 {
        pieces.extend(other_jobs(now, jobs, app).into_iter().filter(|p| q.as_ref().is_none_or(|q| has(&p.name, q) || has(&p.more, q))));
    }
    tell_apart(&mut pieces, &app.parts);
    let head = match &app.parts[..] {
        [only] if q.is_none() && only.job.is_none() && pieces.len() == only.processes.len() => if all_one_file(&only.processes) { "Process" } else { "Program" },
        _ => "Part",
    };
    // An app that's one process has nothing to list, so its own facts are here at once.
    let alone = match (&app.parts[..], &pieces[..]) {
        ([only], [_]) if q.is_none() && only.job.is_none() && !matches!(app.kind, Kind::Windows | Kind::Shared) => only.processes.first().filter(|_| only.processes.len() == 1),
        _ => None,
    };
    let metric = ask.metric;
    let value = metric.now(&app.using);
    let mut line = Lines::new(history, at, ask.range.length(), metric).of(history, &app.name);
    let (mut big, mut span, mut then) = (format!("{} {}", metric.name(), metric.say(value)), String::new(), String::new());
    if line.len() >= 3 {
        let (began, first) = line[0];
        // It only says "the last hour" when it really goes that far back.
        let long = if began < 0.05 {
            ask.range.word().into()
        } else {
            let left = (1.0 - began) * ask.range.length() as f32;
            line.iter_mut().for_each(|p| p.0 = (p.0 - began) / (1.0 - began));
            how_long(left.round() as i64 * if ask.range == Range::Minute { 1 } else { 60 })
        };
        if metric == Metric::Memory {
            let change = value - first;
            big += &match change.abs() >= CHANGE {
                true => format!(", {} {} in the last {long}", if change > 0.0 { "up" } else { "down" }, metric.say(change.abs())),
                false => format!(", steady for the last {long}"),
            };
        }
        (span, then) = (format!("{}, last {long}", metric.name()), metric.say(first));
    }
    let d = Detail {
        head,
        big,
        about: mostly(app),
        busy: base.instead.is_empty().then_some(app.using.processor),
        figures: alone.map_or_else(Vec::new, |p| figures(&p.using, metric != Metric::Memory)),
        pieces: if alone.is_some() { Vec::new() } else { pieces },
        process: alone.cloned(),
        has_details: alone.is_some(),
        growing: growing(verdict) == Some(app.name.as_str()),
        line: fit(line),
        span,
        then,
        now: format!("{} now", metric.say(value)),
        ..base
    };
    Some(opened_up(d, ask))
}

/// The same thing with only its details, when he's asked for those.
fn opened_up(d: Detail, ask: &Ask) -> Detail {
    if !ask.details || !d.has_details {
        return d;
    }
    Detail {
        under: Some(d.title),
        title: "Details".into(),
        details: true,
        whole: false,
        growing: false,
        instead: "",
        about: String::new(),
        big: String::new(),
        busy: None,
        end: (String::new(), 1),
        stop: String::new(),
        pieces: Vec::new(),
        figures: Vec::new(),
        line: Vec::new(),
        ..d
    }
}

/// What the page's own range can't say: how busy the app has been over the last few readings, and the whole of a slow growth.
pub fn settle(d: &mut Detail, minutes: &History, at: u32, seconds: &History, verdict: &Verdict) {
    if d.busy.is_some() && let Some(id) = seconds.apps.iter().position(|a| a.0 == d.app) {
        let last = seconds.moments.iter().rev().take(RECENT).filter_map(|m| m.apps.iter().find(|a| a.0 as usize == id).map(|a| a.1.processor));
        let (n, sum) = last.fold((0, 0.0), |(n, sum), p| (n + 1, sum + p));
        if n > 0 {
            d.busy = Some(sum / n as f32);
        }
    }
    if let (true, Some((_, g))) = (d.growing, verdict.growing()) {
        let (from, to) = ((g.from as u64) << 20, (g.to as u64) << 20);
        let hours = (g.minutes + 30) / 60;
        d.big = format!("Memory {}, up {} in {hours} hours", size(to), size(to.saturating_sub(from)));
        if d.instead.is_empty() {
            (d.about, d.busy) = ("It never drops, so close it and open it again.".into(), None);
        }
        d.line = fit(Lines::new(minutes, at, g.minutes, Metric::Memory).of(minutes, &d.app));
        (d.span, d.then, d.now) = (format!("Memory, last {hours} hours"), size(from), format!("{} now", size(to)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whats_after_a_name_gets_shorter_and_is_never_cut_through() {
        let short = |more: &str| Piece { name: String::new(), more: more.into(), cells: Default::default(), opens: None }.short().to_string();
        assert_eq!((short("9 processes"), short("56 h 24 min, A long chat, sample-scene"), short("waiting 2 min, A chat")), (String::new(), "56 h 24 min".into(), "waiting 2 min".into()));
        assert_eq!((short("opened 26 Dec, 08:00"), short("one.exe, process ID 4"), short("")), ("opened 26 Dec, 08:00".into(), "one.exe".into(), String::new()));
    }
    use crate::pc::{Totals, card};

    fn process(id: u32, file: &str, mb: u64) -> Process {
        Process { key: Key { id, born: 1 }, file: file.into(), name: String::new(), using: Use { processes: 1, memory: mb << 20, ..Use::default() }, threads: 1, handles: 1 }
    }

    fn part(name: &str, chat: bool, processes: Vec<Process>) -> Part {
        let mut using = Use::default();
        processes.iter().for_each(|p| using.add(&p.using));
        Part { name: name.into(), note: String::new(), chat: chat.then(|| processes[0].key), job: None, using, processes }
    }

    fn app(name: &str, kind: Kind, parts: Vec<Part>) -> App {
        let mut using = Use::default();
        parts.iter().for_each(|p| using.add(&p.using));
        App { id: name.into(), name: name.into(), kind, using, largest: 0, program: None, parts }
    }

    fn snapshot() -> Snapshot {
        let mut apps = vec![
            app("T3 Code", Kind::Agents, vec![
                part("Codex's chats", false, vec![process(1, "codex.exe", 3000)]),
                part("Claude chat in one", true, vec![process(2, "claude.exe", 200), process(3, "node.exe", 100)]),
                part("Claude chat in one", true, vec![process(4, "claude.exe", 150)]),
            ]),
            app("Firefox", Kind::App, vec![part("Firefox itself", false, vec![process(10, "firefox.exe", 300), process(11, "firefox.exe", 500)])]),
            app("Windows", Kind::Windows, vec![part("Windows services", false, vec![process(20, "svchost.exe", 900)])]),
            App { using: Use { memory: 2000 << 20, ..Use::default() }, ..app("Shared by all apps", Kind::Shared, vec![Part { name: "Windows' core and drivers".into(), note: String::new(), chat: None, job: None, using: Use::default(), processes: vec![] }]) },
        ];
        apps.extend((0..8).map(|i| app(&format!("Small {i}"), Kind::App, vec![part("x", false, vec![process(100 + i, "small.exe", 60 - i as u64)])])));
        let used = apps.iter().map(|a| a.using.memory).sum();
        let card = card::State { memory: 12 << 30, used: 1 << 30, busy: 3, celsius: 44, ..Default::default() };
        Snapshot { totals: Totals { memory: 32 << 30, memory_used: used, card: Some(card), ..Default::default() }, jobs: Vec::new(), apps }
    }

    fn history(s: &Snapshot) -> History {
        let mut h = History::default();
        (0..=60).for_each(|i| h.push(1000 + i, s));
        h
    }

    fn fine() -> Verdict {
        Verdict::Fine { app: "T3 Code".into(), memory: 1, most: true }
    }

    #[test]
    fn windows_is_named_when_its_what_keeps_the_pc_busy() {
        // T3 Code at 8%, what's shared at 40%, and Windows with these parts.
        let busy = |parts: &[(&str, f32)]| {
            let mut s = snapshot();
            s.apps[0].using.processor = 8.0;
            s.apps[0].using.files = 8 << 20;
            s.apps[3].using.processor = 40.0;
            s.apps[3].using.files = 40 << 20;
            let windows = &mut s.apps[2];
            windows.parts = parts.iter().map(|(name, p)| Part { using: Use { processor: *p, files: (*p as u64) << 20, ..Use::default() }, ..part(name, false, vec![]) }).collect();
            windows.using.processor = parts.iter().map(|p| p.1).sum();
            windows.using.files = (windows.using.processor as u64) << 20;
            s.totals.processor = 73.0;
            s
        };
        let says = |s: &Snapshot, metric| sentence(s, metric, &fine());
        let one_part = busy(&[("Windows services", 2.0), ("Defender, the virus scanner", 22.0), ("Desktop, taskbar, and folders", 1.0)]);
        assert_eq!(says(&one_part, Metric::Processor), "Processor at 73%. Windows is using 25%, mainly Defender, the virus scanner.");
        assert!(says(&one_part, Metric::Files).ends_with(". Windows is using 25 MB/s, mainly Defender, the virus scanner."), "{}", says(&one_part, Metric::Files));
        let no_part = busy(&[("Windows services", 9.0), ("Defender, the virus scanner", 8.0), ("Desktop, taskbar, and folders", 8.0)]);
        assert_eq!(says(&no_part, Metric::Processor), "Processor at 73%. Windows is using 25%.");
        let small = busy(&[("Defender, the virus scanner", 3.0)]);
        assert_eq!(says(&small, Metric::Processor), "Processor at 73%. T3 Code is using 8.0%.");
        // Only when nothing has more does it say so.
        let mut alone = one_part.clone();
        alone.apps[3].using.processor = 20.0;
        assert_eq!(says(&alone, Metric::Processor), "Processor at 73%. Windows is using the most, 25%, mainly Defender, the virus scanner.");
        let even = busy(&[("Windows services", 12.0), ("Defender, the virus scanner", 12.0)]);
        assert!(!says(&even, Metric::Processor).contains("mainly"));
        // Memory and graphics never name it, and nothing about it can be ended.
        let mut card = one_part.clone();
        card.apps[2].using.graphics = 900 << 20;
        card.apps[0].using.graphics = 100 << 20;
        assert!(says(&card, Metric::Graphics).contains("T3 Code is using 100 MB") && !says(&card, Metric::Memory).contains("Windows"));
        assert!(!Kind::Windows.can_end());
        // The same at a moment in the past, where only the whole of it is known.
        let past = |s: &Snapshot, metric| then(&history(s), 1060, Range::Hour, metric, 1030).unwrap();
        assert_eq!(past(&alone, Metric::Processor).says, "Windows was the busiest, with 25% of the processor.");
        assert_eq!(past(&one_part, Metric::Processor).says, "Windows used 25% of the processor.");
        assert_eq!(past(&one_part, Metric::Files).says, "Windows read and wrote 25 MB/s.");
        assert_eq!(past(&small, Metric::Processor).says, "T3 Code used 8.0% of the processor.");
        assert!(past(&one_part, Metric::Memory).says.starts_with("T3 Code had"));
        let (words, _) = since_then(&past(&one_part, Metric::Processor), &one_part);
        assert_eq!(words, "Windows used 25% of the processor.");
    }

    #[test]
    fn minutes_nobody_asked_the_graphics_card_are_left_out() {
        let mut s = snapshot();
        let mut h = history(&s);
        s.apps[0].using.graphics = 700 << 20;
        (61..=65).for_each(|i| h.push(1000 + i, &s));
        let on_card = |range| picture(&s, &h, 1065, &Ask { metric: Metric::Graphics, range, ..Ask::default() }).moments.len();
        assert_eq!((on_card(Range::Hour), picture(&s, &h, 1065, &Ask::default()).moments.len()), (5, 61));
    }

    #[test]
    fn the_picture_adds_up_to_the_total_at_every_moment() {
        let s = snapshot();
        let p = picture(&s, &history(&s), 1060, &Ask::default());
        let names: Vec<_> = p.bands.iter().map(|b| b.name.as_str()).collect();
        assert_eq!((names[0], names[1], names[2]), ("Shared by all apps", "Windows", "8 smaller apps"));
        assert_eq!(names.last(), Some(&"T3 Code"));
        assert_eq!(p.moments.len(), 61);
        assert_eq!((p.moments[0].0, p.moments[60].0), (0.0, 1.0));
        let used = s.totals.memory_used as f32 / MB;
        assert!(p.moments.iter().all(|m| (m.1.iter().sum::<f32>() - used).abs() < 1.0));
        assert_eq!(p.top, 32768.0);
    }

    #[test]
    fn an_app_that_has_closed_stays_in_the_picture_and_leaves_the_list() {
        let (before, mut after) = (snapshot(), snapshot());
        after.apps.retain(|a| a.name != "Firefox");
        let mut h = history(&before);
        h.push(1061, &after);
        let p = picture(&after, &h, 1061, &Ask::default());
        let band = p.bands.iter().find(|b| b.name == "Firefox").unwrap();
        assert_eq!(band.now, "Closed");
        assert!(rows(&after, &h, 1061, &Ask::default(), &fine(), &Jobs::default()).iter().all(|r| r.name != "Firefox"));
        // And once it's out of the range, it's out of the picture.
        (1062..1130).for_each(|m| h.push(m, &after));
        assert!(picture(&after, &h, 1129, &Ask::default()).bands.iter().all(|b| b.name != "Firefox"));
    }

    #[test]
    fn a_moment_says_what_was_open_then() {
        let (before, mut after) = (snapshot(), snapshot());
        after.apps.retain(|a| a.name != "Firefox");
        after.apps[0].using.processor = 40.0;
        let mut h = history(&before);
        (1061..1070).for_each(|m| h.push(m, &after));
        let at = |minute, metric| then(&h, 1069, Range::Hour, metric, minute);
        let old = at(1030, Metric::Memory).unwrap();
        assert_eq!(old.rows[..4].iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["T3 Code", "Shared by all apps", "Windows", "Firefox"]);
        assert_eq!((old.rows.len(), old.sort, old.rows[3].cells[0].text.as_str()), (before.apps.len(), Sort::Memory, "800 MB"));
        assert_eq!(old.says, format!("T3 Code had the most, 3.4 GB of the {} in use.", size(before.totals.memory_used)));
        // Beside now: what it has today, and that Firefox has closed.
        let (says, today) = since_then(&old, &after);
        assert!(says.ends_with("in use. It has 3.4 GB now."), "{says}");
        assert_eq!((today[0].text.as_str(), today[3].text.as_str(), today[3].faint), ("3.4 GB", "Closed", true));
        assert!(at(1065, Metric::Memory).unwrap().rows.iter().all(|r| r.name != "Firefox"));
        let busy = at(1065, Metric::Processor).unwrap();
        assert_eq!((busy.sort, busy.rows[0].cells[1].text.as_str()), (Sort::Processor, "40%"));
        assert_eq!(since_then(&busy, &after).0, "T3 Code was the busiest, with 40% of the processor.");
        assert_eq!(at(1065, Metric::Graphics).unwrap().sort, Sort::Memory);
        // Too old for an hour, though a day still has it, and one nobody wrote down.
        assert!(at(1005, Metric::Memory).is_none() && then(&h, 1069, Range::Day, Metric::Memory, 1005).is_some());
        assert!(at(999, Metric::Memory).is_none());
    }

    #[test]
    fn the_arrow_keys_go_from_moment_to_moment_and_over_a_gap() {
        let s = snapshot();
        let mut h = history(&s);
        (1200..=1300).for_each(|m| h.push(m, &s));
        let go = |range, from, by| step(&h, 1300, range, from, by);
        assert_eq!(go(Range::Hour, None, -1), Some(1300));
        assert_eq!((go(Range::Hour, Some(1300), -1), go(Range::Hour, Some(1299), 1), go(Range::Hour, Some(1300), 1)), (Some(1299), Some(1300), Some(1300)));
        assert_eq!(go(Range::Hour, Some(1240), -1), Some(1240));
        assert_eq!((go(Range::Day, Some(1300), -1), go(Range::Day, Some(1205), -1), go(Range::Day, Some(1060), 1)), (Some(1285), Some(1060), Some(1200)));
        assert_eq!(step(&History::default(), 1300, Range::Hour, None, 1), None);
    }

    #[test]
    fn sorted_the_way_it_was_asked() {
        let s = snapshot();
        let h = history(&s);
        let names = |ask: &Ask| rows(&s, &h, 1060, ask, &fine(), &Jobs::default()).into_iter().map(|r| r.name).collect::<Vec<_>>();
        assert_eq!(names(&Ask::default())[..4], ["T3 Code", "Shared by all apps", "Windows", "Firefox"]);
        assert_eq!(names(&Ask { sort: Sort::Name, ..Default::default() })[0], "Firefox");
        assert_eq!(names(&Ask { turned: true, ..Default::default() }).last().unwrap(), "T3 Code");
        // All of them are at nothing here, so they stay in the order of their memory.
        assert_eq!(names(&Ask { sort: Sort::Processor, ..Default::default() })[0], "T3 Code");
        for turned in [false, true] {
            let last = names(&Ask { windows_last: true, turned, ..Default::default() });
            assert_eq!(last[last.len() - 2..], ["Windows", "Shared by all apps"]);
            assert_eq!(last[..last.len() - 2], names(&Ask { turned, ..Default::default() }).into_iter().filter(|n| n != "Windows" && n != "Shared by all apps").collect::<Vec<_>>());
        }
    }

    #[test]
    fn found_by_name_file_or_number() {
        let s = snapshot();
        let h = history(&s);
        let look = |find: &str| {
            let ask = Ask { find: find.into(), ..Default::default() };
            let rows = rows(&s, &h, 1060, &ask, &fine(), &Jobs::default());
            let first = rows.first().map(|r| r.name.clone());
            let inside = detail(&s, &h, 1060, &ask, first.as_deref(), &fine(), &Jobs::default()).map_or(vec![], |d| d.pieces.into_iter().map(|p| p.more).collect());
            (rows.len(), first.unwrap_or_default(), inside)
        };
        assert_eq!(look(" FIRE "), (1, "Firefox".into(), vec!["process ID 11".into(), "process ID 10".into()]));
        assert_eq!(look("node.exe"), (1, "T3 Code".into(), vec!["process ID 3".into()]));
        assert_eq!(look("20"), (1, "Windows".into(), vec!["process ID 20".into()]));
        assert_eq!(look("nothing like this").0, 0);
    }

    #[test]
    fn the_right_side_goes_from_the_app_to_a_chat_to_one_process() {
        let s = snapshot();
        let h = history(&s);
        let mut ask = Ask { app: Some("T3 Code".into()), ..Default::default() };
        let at = |ask: &Ask| detail(&s, &h, 1060, ask, None, &fine(), &Jobs::default()).unwrap();
        let whole = at(&ask);
        assert_eq!((whole.end.0.as_str(), whole.end.1, whole.keys.len()), ("Stops 2 Claude chats and Codex", 3, 4));
        assert_eq!((whole.span.as_str(), whole.then.as_str(), whole.now.as_str()), ("Memory, last hour", "3.4 GB", "3.4 GB now"));
        assert_eq!(whole.big, "Memory 3.4 GB, steady for the last hour");
        assert_eq!(whole.say(), "Mostly Codex's chats. It isn't busy right now.");
        // Two chats with one name stay apart.
        let Some(Inside::Part(name, chat)) = whole.pieces[1].opens.clone() else { panic!("{:?}", whole.pieces[1]) };
        ask.part = Some((name, chat));
        let chat = at(&ask);
        assert_eq!((chat.end.0.as_str(), chat.keys.len(), chat.under.as_deref()), ("Ends this chat, not the rest of T3 Code. Unsaved work is lost", 2, Some("T3 Code")));
        let Some(Inside::Process(key)) = chat.pieces[1].opens.clone() else { panic!() };
        ask.process = Some(key);
        let one = at(&ask);
        assert_eq!((one.title.as_str(), one.keys.clone(), one.big.as_str()), ("node.exe", vec![key], "Memory 100 MB, 3% of what T3 Code has"));
        assert_eq!(one.say(), "One of 2 processes in Claude chat in one.");
        // Its details are one step further in, with nothing to press by mistake.
        ask.details = true;
        let details = at(&ask);
        assert_eq!((details.title.as_str(), details.under.as_deref(), details.app.as_str()), ("Details", Some("node.exe"), "T3 Code"));
        assert!(details.end.0.is_empty() && !details.whole && details.process == one.process && details.say().is_empty());
        ask.back();
        assert_eq!(at(&ask), one);
        // It has ended since, so the page goes back a step and never to something else with its number.
        ask.process = Some(Key { id: key.id, born: 2 });
        assert_eq!(at(&ask).title, "Claude chat in one");
        assert!(!detail(&s, &h, 1060, &Ask { app: Some("Windows".into()), ..Default::default() }, None, &fine(), &Jobs::default()).unwrap().instead.is_empty());
    }

    #[test]
    fn a_job_says_whose_it_is_and_what_stopping_it_does() {
        let mut s = snapshot();
        let id = "3-1798261488";
        let root = Key { id: 3, born: (1798261488 + 11_644_473_600) * 10_000_000 };
        let work = Process { key: root, ..process(3, "cargo.exe", 900) };
        s.apps[0].parts[1] = Part { note: "Catalog build, sample-catalog".into(), job: Some(id.into()), chat: Some(root), ..part("cargo test", true, vec![work.clone()]) };
        s.jobs = vec![AtWork { id: id.into(), root, app: T3.into(), using: work.using, processes: vec![work] }];
        let mut jobs = Jobs::read(crate::pc::jobs::tests::SAMPLE).unwrap();
        let h = history(&s);
        let mut ask = Ask { app: Some(T3.into()), ..Default::default() };
        let at = |ask: &Ask, s: &Snapshot, jobs: &Jobs| detail(s, &h, 1060, ask, None, &fine(), jobs).unwrap();
        let all = at(&ask, &s, &jobs);
        assert!(all.pieces[1].name == "cargo test" && all.pieces[1].more.ends_with(", Catalog build, sample-catalog"), "{:?}", all.pieces[1]);
        // The one that waits is last, says so, and has no numbers, so the rest still adds up.
        let last = all.pieces.last().unwrap();
        assert_eq!((last.name.as_str(), last.more.as_str(), last.cells[0].text.as_str()), ("editor-run", "waiting 1 min, Index review, sample-catalog", ""));
        // It's found by its name or its chat's too, and only then.
        let typed = |find: &str| at(&Ask { find: find.into(), ..ask.clone() }, &s, &jobs).pieces.iter().any(|p| p.name == "editor-run");
        assert!(typed("editor") && typed("index") && !typed("cargo"));
        ask.job = Some("line-7".into());
        let d = at(&ask, &s, &jobs);
        assert!(d.stop.is_empty() && d.keys.is_empty() && d.facts.contains(&("Because".into(), "memory is short".into())));
        // One that runs can be stopped, and nothing else on the page can end more than it.
        ask.job = Some(id.into());
        for born in [None, Some(root.born + 1)] {
            jobs.jobs[1].born_100ns = born;
            let d = at(&ask, &s, &jobs);
            assert!(d.stop.is_empty() && d.root.is_none() && d.instead.contains("can't verify"));
        }
        jobs.jobs[1].born_100ns = Some(root.born);
        let d = at(&ask, &s, &jobs);
        assert_eq!((d.title.as_str(), d.under.as_deref(), d.root, d.end.0.as_str()), ("cargo test", Some(T3), Some(root), ""));
        assert_eq!((d.stop.as_str(), d.stops.as_str()), ("Stop cargo test?", "1 program ends."));
        assert!(d.big == "Memory 900 MB" && d.about.starts_with("It's been running for ") && d.has_details, "{d:?}");
        // Once it has finished, the page is back at the app.
        s.jobs.clear();
        assert_eq!(at(&ask, &s, &jobs).title, T3);
    }

    #[test]
    fn the_bold_line_says_how_much_and_which_way() {
        let (before, mut after) = (snapshot(), snapshot());
        after.apps[1].using.memory += 2 << 30;
        // Later than a day after the clock's start, as it always is.
        let mut h = History::default();
        (0..=60).for_each(|i| h.push(50_000 + i, &before));
        h.push(50_061, &after);
        let look = |at, ask: &Ask| detail(&after, &h, at, &Ask { app: Some("Firefox".into()), ..ask.clone() }, None, &fine(), &Jobs::default()).unwrap();
        let hour = look(50_061, &Ask::default());
        assert_eq!((hour.big.as_str(), hour.then.as_str(), hour.now.as_str()), ("Memory 2.8 GB, up 2.0 GB in the last hour", "800 MB", "2.8 GB now"));
        // An hour of history is all there is, so it never says a day, and the line starts at the left.
        let day = look(50_061, &Ask { range: Range::Day, ..Ask::default() });
        assert_eq!((day.big.as_str(), day.span.as_str()), ("Memory 2.8 GB, up 2.0 GB in the last 1 h 1 min", "Memory, last 1 h 1 min"));
        assert_eq!((day.line[0].0, day.line.last().unwrap().0), (0.0, 1.0));
        // Another tab's picture has that tab's number over it.
        let busy = look(50_061, &Ask { metric: Metric::Processor, ..Ask::default() });
        assert_eq!((busy.big.as_str(), busy.span.as_str()), ("Processor 0%", "Processor, last hour"));
        // One that only just opened has no past to speak of.
        assert_eq!(detail(&after, &History::default(), 50_061, &Ask::default(), Some("Firefox"), &fine(), &Jobs::default()).unwrap().big, "Memory 2.8 GB");
    }

    #[test]
    fn how_busy_it_is_comes_from_the_last_few_readings() {
        let mut s = snapshot();
        let mut seconds = History::default();
        let mut say = |processor: f32, times: u32| {
            s.apps[1].using.processor = processor;
            let from = seconds.moments.last().map_or(1000, |m| m.minute + 1);
            (from..from + times).for_each(|n| seconds.push(n, &s));
            let mut d = detail(&s, &History::default(), 1060, &Ask::default(), Some("Firefox"), &fine(), &Jobs::default()).unwrap();
            settle(&mut d, &History::default(), 1060, &seconds, &fine());
            d.say()
        };
        assert_eq!(say(1.0, 20), "It isn't busy right now.");
        assert_eq!(say(30.0, 1), "It isn't busy right now.", "one reading alone doesn't change it");
        assert_eq!(say(30.0, 5), "It's busy.");
        assert_eq!(say(30.0, 10), "It's very busy.");
    }

    #[test]
    fn a_slow_growth_is_shown_whole() {
        let mut s = snapshot();
        let mut h = History::default();
        for n in 0..=300u64 {
            s.apps[1].using.memory = (400 + n * 9) << 20;
            h.push(1000 + n as u32, &s);
        }
        let growth = super::super::warn::Growth { from: 400, to: 3100, minutes: 300 };
        let verdict = Verdict::Leak { app: "Firefox".into(), growth };
        let mut d = detail(&s, &h, 1300, &Ask::default(), Some("Firefox"), &verdict, &Jobs::default()).unwrap();
        settle(&mut d, &h, 1300, &History::default(), &verdict);
        assert_eq!((d.big.as_str(), d.span.as_str()), ("Memory 3.0 GB, up 2.6 GB in 5 hours", "Memory, last 5 hours"));
        assert_eq!((d.then.as_str(), d.now.as_str(), d.line.len()), ("400 MB", "3.0 GB now", 301));
        assert_eq!(d.say(), "It never drops, so close it and open it again.");
    }

    #[test]
    fn an_app_that_is_one_process_goes_straight_to_its_facts() {
        let s = snapshot();
        let at = |ask: &Ask| detail(&s, &History::default(), 1060, ask, None, &fine(), &Jobs::default()).unwrap();
        let ask = Ask { app: Some("Small 0".into()), ..Ask::default() };
        let d = at(&ask);
        assert!(d.pieces.is_empty() && d.process.is_some() && d.whole && d.has_details && d.end.0 == LOST);
        assert_eq!(d.figures.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["Processor", "Graphics memory", "Files"]);
        assert_eq!(at(&Ask { details: true, ..ask }).under.as_deref(), Some("Small 0"));
        // Windows is never closed, whole or in part, and says so.
        let windows = at(&Ask { app: Some("Windows".into()), ..Ask::default() });
        assert!(windows.end.0.is_empty() && windows.say() == "Windows needs all of this, so it can't be closed.");
        let one = at(&Ask { app: Some("Windows".into()), process: Some(Key { id: 20, born: 1 }), ..Ask::default() });
        assert!(one.end.0.is_empty() && one.say().ends_with("Windows needs it, so it can't be closed."), "{}", one.say());
    }

    #[test]
    fn a_browsers_parts_say_what_they_are_and_what_ending_them_does() {
        let mut s = snapshot();
        let parts = vec![
            part(apps::TABS, false, vec![process(12, "firefox.exe", 900), process(13, "firefox.exe", 500)]),
            part("Firefox itself", false, vec![process(10, "firefox.exe", 300)]),
            part("Drawing the pages", false, vec![process(11, "firefox.exe", 200)]),
        ];
        s.apps[1] = app("Firefox", Kind::App, parts);
        let at = |s: &Snapshot, ask: Ask| detail(s, &History::default(), 1060, &Ask { app: Some("Firefox".into()), ..ask }, None, &fine(), &Jobs::default()).unwrap();
        let one = |id| Ask { process: Some(Key { id, born: 1 }), ..Ask::default() };
        let all = at(&s, Ask::default());
        assert_eq!((all.head, all.about.as_str()), ("Part", "Mostly tabs and extensions."));
        let tabs = at(&s, Ask { part: Some((apps::TABS.into(), None)), ..Ask::default() });
        assert_eq!((tabs.title.as_str(), tabs.about.as_str()), ("Tabs and extensions", "In 2 processes. Windows doesn't say which tab is which."));
        assert_eq!(tabs.end.0, "Ends these 2, not the rest of Firefox. Unsaved work is lost");
        // One alone opens under the name its row had, and one of several under its file's.
        let drawing = at(&s, one(11));
        assert_eq!((drawing.title.as_str(), drawing.end.0.as_str()), ("Drawing the pages", "Ends this one, not the rest of Firefox. Unsaved work is lost"));
        assert_eq!((at(&s, one(12)).title.as_str(), at(&s, one(12)).about.as_str()), ("firefox.exe", "One of 2 processes in tabs and extensions."));
        // The rest can't go on without its main one, so ending that never promises they will.
        assert_eq!(at(&s, one(10)).end.0, "Ends all of Firefox. Unsaved work is lost");
        let more = part("Firefox itself", false, vec![process(10, "firefox.exe", 300), process(14, "firefox.exe", 250)]);
        s.apps[1].parts[1] = more;
        assert_eq!(at(&s, one(10)).end.0, "Ends this one and everything it opened. Unsaved work is lost");
        assert_eq!(at(&s, Ask { part: Some(("Firefox itself".into(), None)), ..Ask::default() }).end.0, "Ends all of Firefox. Unsaved work is lost");
    }

    #[test]
    fn a_process_goes_by_what_it_is_and_not_only_its_file() {
        let named = |id, file: &str, name: &str| Process { name: name.into(), ..process(id, file, 100 - id as u64) };
        let rows = |list: &[Process], looking| pieces_of(list, "Firefox", looking).into_iter().map(|p| (p.name, p.more)).collect::<Vec<_>>();
        let list = [named(1, "svchost.exe", "Windows Audio"), named(2, "svchost.exe", "Power: Manages the power plan"), named(3, "RuntimeBroker.exe", "Runtime Broker"), named(4, "tool.exe", "")];
        let row = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(rows(&list, false), [row("Windows Audio", ""), row("Power", "Manages the power plan"), row("Runtime Broker", "RuntimeBroker.exe"), row("tool.exe", "")]);
        assert_eq!(rows(&list[2..3], true), [row("Runtime Broker", "RuntimeBroker.exe, process ID 3")]);
        assert!(holds(&list[0], "audio") && holds(&list[0], "svchost") && !holds(&list[1], "audio"));
        // The app's own name is over the list already.
        assert_eq!(rows(&[named(5, "firefox.exe", "Firefox"), named(6, "crash.exe", "")], false)[0].0, "firefox.exe");
    }

    #[test]
    fn processes_with_one_name_are_told_apart_by_when_they_opened() {
        const MINUTE: i64 = 600_000_000;
        let born = |id: u32, born: i64| Process { key: Key { id, born }, ..process(id, "a.exe", 100 - id as u64) };
        let names = |list: &[Process]| pieces_of(list, "", false).into_iter().map(|p| (p.name, p.more)).collect::<Vec<_>>();
        let start = 134_427_456_000_000_000 / MINUTE * MINUTE;
        let apart = names(&[born(1, start), born(2, start + 5 * MINUTE)]);
        assert!(apart[0].0.starts_with("Opened ") && apart[0].0 != apart[1].0 && apart[0].1.is_empty(), "{apart:?}");
        // In the same minute they get their seconds, and in the same second their numbers.
        let close = names(&[born(1, start), born(2, start + 70_000_000), born(3, start + 5 * MINUTE)]);
        assert_eq!((close[0].0.matches(':').count(), close[1].0.matches(':').count(), close[2].0.matches(':').count()), (2, 2, 1));
        assert!(close[0].0 != close[1].0 && close[0].1.is_empty());
        assert_eq!(names(&[born(1, start), born(2, start + 5)])[1].1, "process ID 2");
        // A file's name is enough when nothing else has it.
        assert_eq!(names(&[born(1, start), process(9, "b.exe", 1)])[0], ("a.exe".into(), String::new()));
    }

    /// From what he types to the job itself.
    #[test]
    fn a_job_that_waits_is_found_from_the_list() {
        let (s, jobs) = (snapshot(), Jobs::read(crate::pc::jobs::tests::SAMPLE).unwrap());
        let h = history(&s);
        let job = jobs.jobs.iter().find(|j| j.waits()).unwrap();
        let mut ask = Ask { find: job.name().into(), ..Ask::default() };
        assert!(s.apps.iter().all(|a| !found(a, &job.name().to_lowercase())), "the sample has it somewhere else as well");
        let list = rows(&s, &h, 1060, &ask, &fine(), &jobs);
        assert_eq!(list.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), [T3]);
        assert_eq!(how_many(&s, &ask, &jobs), 1);
        ask.app = Some(list[0].id.clone());
        let d = detail(&s, &h, 1060, &ask, None, &fine(), &jobs).unwrap();
        assert_eq!(d.pieces.iter().map(|p| p.opens.clone()).collect::<Vec<_>>(), [Some(Inside::Job(job.id.clone()))]);
        ask.job = Some(job.id.clone());
        assert_eq!(detail(&s, &h, 1060, &ask, None, &fine(), &jobs).unwrap().title, job.name());
        // Without the jobs there's nothing to find.
        assert!(rows(&s, &h, 1060, &ask, &fine(), &Jobs::default()).is_empty());
    }

    #[test]
    fn two_apps_with_one_name_are_chosen_apart() {
        let mut s = snapshot();
        let twin = |id: &str, name: &str, n: u32| App { id: id.into(), ..app(name, Kind::App, vec![part("Launcher", false, vec![process(n, "launcher.exe", 50)])]) };
        s.apps.extend([twin("a", "Launcher by A", 501), twin("b", "Launcher by B", 502)]);
        let h = history(&s);
        let of = |id: &str| detail(&s, &h, 1060, &Ask { app: Some(id.into()), ..Default::default() }, None, &fine(), &Jobs::default()).unwrap();
        assert_eq!((of("a").keys[0].id, of("b").keys[0].id), (501, 502));
        assert_eq!((of("a").title.as_str(), of("b").title.as_str()), ("Launcher by A", "Launcher by B"));
        assert!(!of("a").same(&of("b")) && of("a").same(&of("a")));
    }

    #[test]
    fn what_is_chosen_is_not_the_same_once_it_has_gone() {
        let mut s = snapshot();
        let h = history(&s);
        let ask = Ask { app: Some("Firefox".into()), process: Some(Key { id: 10, born: 1 }), ..Default::default() };
        let at = |s: &Snapshot| detail(s, &h, 1060, &ask, None, &fine(), &Jobs::default()).unwrap();
        let before = at(&s);
        s.apps[1].parts[0].processes[1].using.memory += 5 << 20;
        assert!(before.same(&at(&s)), "it only uses more");
        s.apps[1].parts[0].processes.remove(0);
        assert!(at(&s).whole && !before.same(&at(&s)), "the page went back to the whole app");
    }

    #[test]
    fn no_two_rows_say_the_same() {
        let twin = |id: u32| part("Claude chat in one", true, vec![process(id, "claude.exe", 10)]);
        let s = Snapshot { apps: vec![app(T3, Kind::Agents, vec![twin(1), twin(2), part("Tools", false, vec![process(3, "a.exe", 1)])])], ..snapshot() };
        let rows = |processes: &[Process]| pieces_of(processes, "x", false).into_iter().map(|p| (p.name, p.more)).collect::<Vec<_>>();
        let d = detail(&s, &History::default(), 1060, &Ask { app: Some(T3.into()), ..Default::default() }, None, &fine(), &Jobs::default()).unwrap();
        let same_second = [process(1, "a.exe", 1), process(2, "a.exe", 1), process(3, "b.exe", 1)];
        for said in [d.pieces.into_iter().map(|p| (p.name, p.more)).collect::<Vec<_>>(), rows(&same_second), rows(&same_second[..2])] {
            assert!(said.iter().enumerate().all(|(i, s)| !said[..i].contains(s)), "{said:?}");
        }
    }

    #[test]
    fn a_change_is_only_said_when_it_matters() {
        let (before, mut after) = (snapshot(), snapshot());
        after.apps[1].using.memory += 2 << 30;
        after.apps[0].using.memory -= 50 << 20;
        let mut h = history(&before);
        h.push(1060, &after);
        let r = rows(&after, &h, 1060, &Ask::default(), &fine(), &Jobs::default());
        let of = |n: &str| r.iter().find(|r| r.name == n).unwrap().change.clone();
        assert_eq!((of("Firefox").as_str(), of("T3 Code").as_str()), ("+2.0 GB", ""));
    }
}
