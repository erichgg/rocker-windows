//! What the page says, worked out from the numbers. Nothing here draws or asks Windows anything, so it can be tested with
//! made-up numbers, and a restyle never touches it.

use std::cmp::Ordering;

use super::apps::{Kind, T3};
use super::history::{History, Moment, Point};
use super::jobs::{Job, Jobs, how_long, seconds};
use super::warn::Verdict;
use super::{App, AtWork, Key, Part, Process, Snapshot, Use, share, size, speed};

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

    fn ago(self) -> &'static str {
        match self {
            Range::Minute => "a minute ago",
            Range::Hour => "an hour ago",
            Range::Day => "a day ago",
        }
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
    pub find: String,
    /// The app whose details are on the right. None is the first in the list.
    pub app: Option<String>,
    pub part: Option<(String, Option<Key>)>,
    pub job: Option<String>,
    pub process: Option<Key>,
}

/// One number in a table. The faint ones are nothing at all.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cell {
    pub text: String,
    pub faint: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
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
    /// Memory, processor, and files.
    pub cells: [Cell; 3],
    pub opens: Option<Inside>,
}

/// The right-hand side.
#[derive(Debug, Clone, PartialEq)]
pub struct Detail {
    pub title: String,
    /// The app it's inside, when it's a part or a process.
    pub under: Option<String>,
    pub kind: Kind,
    pub program: Option<String>,
    pub keys: Vec<Key>,
    pub pieces: Vec<Piece>,
    /// Said in place of the buttons when there's nothing to end here.
    pub instead: &'static str,
    /// What the button that ends it says, and how many seconds it's held.
    pub end: (String, u32),
    /// The whole app is chosen, so it can be asked to close as well.
    pub whole: bool,
    pub growing: bool,
    /// One process: its threads, handles, and number.
    pub process: Option<Process>,
    /// A job: what's known about it, its first process, and what to ask before stopping it.
    pub facts: Vec<(String, String)>,
    pub root: Option<Key>,
    pub stop: String,
    pub line: Vec<(f32, f32)>,
    pub then: String,
    pub now: String,
}

const MB: f32 = 1048576.0;
/// Smaller changes than this are just an app at work.
const CHANGE: f32 = 100.0;
/// How many apps get a colour of their own.
const NAMED: usize = 5;

fn cell(text: String) -> Cell {
    Cell { faint: matches!(text.as_str(), "0" | "0%"), text }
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
    has(&p.file, q) || p.key.id.to_string() == q
}

/// An app counts when its own name, a part of it, a file, or a process number matches.
fn found(a: &App, q: &str) -> bool {
    has(&a.name, q) || a.parts.iter().any(|p| has(&p.name, q) || has(&p.note, q) || p.processes.iter().any(|x| holds(x, q)))
}

/// Every app's place in the range, oldest first, in one pass over the history.
struct Lines {
    /// Where each moment is from 0 to 1.
    places: Vec<f32>,
    /// By the app's place in `History::apps`.
    by_app: Vec<Vec<Option<f32>>>,
}

impl Lines {
    fn new(h: &History, now: u32, range: Range, metric: Metric) -> Lines {
        let length = range.length();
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
pub fn rows(now: &Snapshot, history: &History, at: u32, ask: &Ask, verdict: &Verdict) -> Vec<Row> {
    let lines = Lines::new(history, at, ask.range, Metric::Memory);
    let q = wanted(ask);
    let mut apps: Vec<&App> = now.apps.iter().filter(|a| q.as_ref().is_none_or(|q| found(a, q))).collect();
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
    matches!(v, Verdict::Leak { .. }).then(|| v.app())
}

/// Windows and what's shared are at the bottom because they barely move. Then the smaller apps as one, and then the
/// biggest, with the biggest of all on top.
pub fn picture(now: &Snapshot, history: &History, at: u32, ask: &Ask) -> Picture {
    let lines = Lines::new(history, at, ask.range, ask.metric);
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
    let named: Vec<usize> = apps.iter().take(NAMED).filter(|a| a.1 >= top * 0.004).map(|a| a.0).collect();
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
        (Metric::Memory, _) => format!("{:.1} GB is all there is, {} free", gb(t.memory), size(t.memory.saturating_sub(t.memory_used))),
        (Metric::Processor, _) => "100%".into(),
        (Metric::Graphics, Some(c)) => format!("{:.1} GB on the card. Working {}%, {}°C. Since you opened this page", gb(c.memory), c.busy, c.celsius),
        (Metric::Graphics, None) => "Windows didn't say what the graphics card is doing".into(),
        (Metric::Files, _) => {
            let mut text = format!("Top is {top:.0} MB/s");
            for (i, d) in super::read::space().iter().enumerate() {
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
    let most = now.apps.iter().filter(|a| a.kind != Kind::Shared).max_by(|a, b| metric.now(&a.using).total_cmp(&metric.now(&b.using)));
    let start = match (metric, &t.card) {
        (Metric::Processor, _) => format!("Processor at {}", share(t.processor)),
        (Metric::Graphics, Some(c)) => format!("{:.1} of {:.1} GB in use", c.used as f32 / MB / 1024.0, c.memory as f32 / MB / 1024.0),
        (Metric::Graphics, None) => "No graphics card found".into(),
        _ => format!("{} read and written", speed(t.files)),
    };
    match most.map(|a| (a, metric.now(&a.using))) {
        Some((a, v)) if v > 0.05 => format!("{start}. {} is using the most, {}.", a.name, metric.say(v)),
        _ => format!("{start}."),
    }
}

/// What the four tabs say beside their names.
pub fn tabs(now: &Snapshot) -> [String; 4] {
    let t = &now.totals;
    let card = t.card.as_ref().map_or(String::new(), |c| format!("{}%", c.busy));
    [size(t.memory_used), share(t.processor), card, speed(t.files)]
}

/// Apps a person would call an app, so Windows and leftovers don't count.
pub fn how_many(now: &Snapshot, ask: &Ask) -> usize {
    let q = wanted(ask);
    let counts = |a: &&App| matches!(a.kind, Kind::App | Kind::Agents | Kind::Own) && q.as_ref().is_none_or(|q| found(a, q));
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

fn pieces_of(processes: &[Process]) -> Vec<Piece> {
    let mut list: Vec<&Process> = processes.iter().collect();
    list.sort_by_key(|p| std::cmp::Reverse(p.using.memory));
    let piece = |p: &&Process| {
        let [memory, processor, _, files] = cells(&p.using);
        let more = format!("number {}", p.key.id);
        Piece { name: p.file.clone(), more, cells: [memory, processor, files], opens: Some(Inside::Process(p.key)) }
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

fn part_piece(p: &Part) -> Piece {
    let [memory, processor, _, files] = cells(&p.using);
    let more = match (&p.job, p.chat) {
        (Some(_), Some(root)) => joined(&[&since(root.born), &p.note]),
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
    Piece { name: p.name.clone(), more, cells: [memory, processor, files], opens }
}

fn instead(kind: Kind) -> &'static str {
    match kind {
        Kind::Shared => "Memory Windows can't pin on one app. It goes down as apps close.",
        Kind::Windows => "Windows needs these, so there's nothing to end here.",
        Kind::Own => "This is the app you're looking at.",
        _ => "",
    }
}

/// The chats' jobs that aren't in the list yet: the ones counted under an app of their own, and then the ones that wait. They
/// come last and say so, because the rows above are what adds up to the app's own total.
fn other_jobs(now: &Snapshot, jobs: &Jobs, app: &App) -> Vec<Piece> {
    let nothing = || [Cell::default(), Cell::default(), Cell::default()];
    let mut list = Vec::new();
    let mut elsewhere: Vec<(&Job, &AtWork)> = jobs
        .jobs
        .iter()
        .filter(|j| j.chat.is_some() && !app.parts.iter().any(|p| p.job.as_ref() == Some(&j.id)))
        .filter_map(|j| Some((j, now.jobs.iter().find(|a| a.id == j.id)?)))
        .collect();
    elsewhere.sort_by_key(|(_, a)| std::cmp::Reverse(a.using.memory));
    for (j, a) in elsewhere {
        let [memory, processor, _, files] = cells(&a.using);
        let more = joined(&[&since(a.root.born), &j.whose(), &format!("counted under {}", a.app)]);
        list.push(Piece { name: j.name().into(), more, cells: [memory, processor, files], opens: Some(Inside::Job(j.id.clone())) });
    }
    let mut waiting: Vec<&Job> = jobs.jobs.iter().filter(|j| j.waits()).collect();
    waiting.sort_by_key(|j| j.place.unwrap_or(u32::MAX));
    for j in waiting {
        let more = joined(&[&format!("waiting {}", j.seconds.map_or(String::new(), |s| how_long(s as i64))), &j.whose()]);
        list.push(Piece { name: j.name().into(), more, cells: nothing(), opens: Some(Inside::Job(j.id.clone())) });
    }
    list
}

/// None once the job has finished, so the page goes back to the app.
fn job_detail(now: &Snapshot, jobs: &Jobs, id: &str, base: &Detail) -> Option<Detail> {
    let job = jobs.job(id)?;
    let here = now.jobs.iter().find(|a| a.id == id);
    if !job.waits() && here.is_none() {
        return None;
    }
    let gb = |g: f64| format!("{g:.1} GB");
    let asked = job.asked_gb.map(|g| match job.over_gb.filter(|o| *o >= 0.05) {
        Some(over) => format!("{}, and it's {} over", gb(g), gb(over)),
        None => gb(g),
    });
    let using = here.map(|a| format!("{} of memory, {} of the processor", size(a.using.memory), share(a.using.processor)));
    let facts = [
        ("Chat", job.title().map(String::from)),
        ("Project", job.project().map(String::from)),
        ("State", job.paused().then(|| "Paused".to_string())),
        ("Elapsed", here.map(|a| since(a.root.born))),
        ("Waiting", job.seconds.filter(|_| job.waits()).map(|s| how_long(s as i64))),
        ("Place in line", job.position().map(|p| p.to_string())),
        ("Because", job.waiting_for.clone().filter(|_| job.waits())),
        ("Using", using),
        ("Job memory", Some(job.memory_detail()).filter(|s| !s.is_empty())),
        ("Asked for", asked),
    ];
    let facts = facts.into_iter().filter_map(|(n, v)| Some((n.to_string(), v?))).collect();
    let n = here.map_or(0, |a| a.processes.len());
    let whose = job.title().map_or(String::new(), |t| format!(" for \u{201C}{t}\u{201D}"));
    let stop = format!("Stop {}{whose}? {} end{}, and the chat goes on.", job.name(), counted(n), if n == 1 { "s" } else { "" });
    Some(Detail {
        title: job.name().into(),
        under: Some(base.title.clone()),
        // A job's own program isn't the app's, so there's no folder to open.
        program: None,
        keys: here.map(|a| a.processes.iter().map(|p| p.key).collect()).unwrap_or_default(),
        pieces: here.map(|a| pieces_of(&a.processes)).unwrap_or_default(),
        instead: if job.waits() { "It hasn't started, so there's nothing to stop." } else { "" },
        end: (String::new(), 1),
        whole: false,
        facts,
        root: here.map(|a| a.root),
        stop: if here.is_some() { stop } else { String::new() },
        ..base.clone()
    })
}

/// What the button says, so it's plain what stops with an app that runs agents.
fn ending(a: &App) -> (String, u32) {
    if a.kind != Kind::Agents {
        return ("Hold to end".into(), 1);
    }
    let chats = a.parts.iter().filter(|p| p.chat.is_some() && p.job.is_none()).count();
    let codex = a.parts.iter().any(|p| p.name.starts_with("Codex"));
    let claude = match chats {
        0 => String::new(),
        1 => "1 Claude chat".into(),
        n => format!("{n} Claude chats"),
    };
    let what = match (claude.is_empty(), codex) {
        (true, false) => return ("Hold to end".into(), 1),
        (true, true) => "Codex".into(),
        (false, true) => format!("{claude} and Codex"),
        (false, false) => claude,
    };
    (format!("Hold to end {what}"), 3)
}

/// The right-hand side: the app that's chosen, a part of it, or one process.
pub fn detail(now: &Snapshot, history: &History, at: u32, ask: &Ask, first: Option<&str>, verdict: &Verdict, jobs: &Jobs) -> Option<Detail> {
    let named = |n: &str| now.apps.iter().find(|a| a.name == n);
    let app = ask.app.as_deref().and_then(named).or_else(|| first.and_then(named))?;
    let chosen = ask.app.as_deref() == Some(&app.name);
    let part = ask.part.as_ref().filter(|_| chosen).and_then(|(n, c)| app.parts.iter().find(|p| p.name == *n && p.chat == *c));
    let process = ask.process.filter(|_| chosen).and_then(|k| {
        let of_jobs = now.jobs.iter().filter(|a| ask.job.as_ref() == Some(&a.id)).flat_map(|a| &a.processes);
        app.parts.iter().flat_map(|p| &p.processes).chain(of_jobs).find(|p| p.key == k)
    });
    let base = Detail {
        title: app.name.clone(),
        under: None,
        kind: app.kind,
        program: app.program.clone(),
        keys: app.keys(),
        pieces: Vec::new(),
        instead: instead(app.kind),
        end: ending(app),
        whole: true,
        growing: false,
        process: None,
        facts: Vec::new(),
        root: None,
        stop: String::new(),
        line: Vec::new(),
        then: String::new(),
        now: String::new(),
    };
    if let Some(p) = process {
        let end = ("Hold to end".into(), 1);
        return Some(Detail { title: p.file.clone(), under: Some(app.name.clone()), keys: vec![p.key], end, whole: false, process: Some(p.clone()), ..base });
    }
    if let Some(d) = ask.job.as_ref().filter(|_| chosen).and_then(|id| job_detail(now, jobs, id, &base)) {
        return Some(d);
    }
    if let Some(p) = part {
        let end = (if p.chat.is_some() { "Hold to end this chat" } else { "Hold to end" }.into(), 1);
        let keys = p.processes.iter().map(|x| x.key).collect();
        return Some(Detail { title: p.name.clone(), under: Some(app.name.clone()), keys, end, whole: false, pieces: pieces_of(&p.processes), ..base });
    }
    let q = wanted(ask).filter(|q| !has(&app.name, q));
    let mut pieces: Vec<Piece> = match (&app.parts[..], &q) {
        // One part is the app itself, so go straight to what's in it.
        ([only], None) if !only.processes.is_empty() && only.job.is_none() => pieces_of(&only.processes),
        (_, None) => app.parts.iter().map(part_piece).collect(),
        // Found by something inside it, so show what was found.
        (_, Some(q)) => {
            let mut list = Vec::new();
            for p in &app.parts {
                if has(&p.name, q) || has(&p.note, q) {
                    list.push(part_piece(p));
                } else {
                    list.extend(pieces_of(&p.processes.iter().filter(|x| holds(x, q)).cloned().collect::<Vec<_>>()));
                }
            }
            list
        }
    };
    if app.name == T3 {
        pieces.extend(other_jobs(now, jobs, app).into_iter().filter(|p| q.as_ref().is_none_or(|q| has(&p.name, q) || has(&p.more, q))));
    }
    let line = if app.kind == Kind::Shared { Vec::new() } else { Lines::new(history, at, ask.range, ask.metric).of(history, &app.name) };
    let then = match line.first() {
        // Only when the line really goes that far back.
        Some((x, v)) if *x < 0.05 => format!("{} {}", ask.metric.say(*v), ask.range.ago()),
        Some((_, v)) => format!("{} at first", ask.metric.say(*v)),
        None => String::new(),
    };
    let value = format!("{} now", ask.metric.say(ask.metric.now(&app.using)));
    Some(Detail { pieces, growing: growing(verdict) == Some(app.name.as_str()), line: fit(line), then, now: value, ..base })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pc::{Totals, card};

    fn process(id: u32, file: &str, mb: u64) -> Process {
        Process { key: Key { id, born: 1 }, file: file.into(), using: Use { processes: 1, memory: mb << 20, ..Use::default() }, threads: 1, handles: 1 }
    }

    fn part(name: &str, chat: bool, processes: Vec<Process>) -> Part {
        let mut using = Use::default();
        processes.iter().for_each(|p| using.add(&p.using));
        Part { name: name.into(), note: String::new(), chat: chat.then(|| processes[0].key), job: None, using, processes }
    }

    fn app(name: &str, kind: Kind, parts: Vec<Part>) -> App {
        let mut using = Use::default();
        parts.iter().for_each(|p| using.add(&p.using));
        App { name: name.into(), kind, using, largest: 0, program: None, parts }
    }

    fn snapshot() -> Snapshot {
        let mut apps = vec![
            app("T3 Code", Kind::Agents, vec![
                part("Codex, all its chats", false, vec![process(1, "codex.exe", 3000)]),
                part("Claude chat in one", true, vec![process(2, "claude.exe", 200), process(3, "node.exe", 100)]),
                part("Claude chat in one", true, vec![process(4, "claude.exe", 150)]),
            ]),
            app("Firefox", Kind::App, vec![part("Firefox itself", false, vec![process(10, "firefox.exe", 300), process(11, "firefox.exe", 500)])]),
            app("Windows", Kind::Windows, vec![part("Windows services", false, vec![process(20, "svchost.exe", 900)])]),
            App { using: Use { memory: 2000 << 20, ..Use::default() }, ..app("Shared and drivers", Kind::Shared, vec![Part { name: "Windows core and drivers".into(), note: String::new(), chat: None, job: None, using: Use::default(), processes: vec![] }]) },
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
        Verdict::Fine { app: "T3 Code".into(), memory: 1 }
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
        assert_eq!((names[0], names[1], names[2]), ("Shared and drivers", "Windows", "8 smaller apps"));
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
        assert!(rows(&after, &h, 1061, &Ask::default(), &fine()).iter().all(|r| r.name != "Firefox"));
        // And once it's out of the range, it's out of the picture.
        (1062..1130).for_each(|m| h.push(m, &after));
        assert!(picture(&after, &h, 1129, &Ask::default()).bands.iter().all(|b| b.name != "Firefox"));
    }

    #[test]
    fn sorted_the_way_it_was_asked() {
        let s = snapshot();
        let h = history(&s);
        let names = |ask: &Ask| rows(&s, &h, 1060, ask, &fine()).into_iter().map(|r| r.name).collect::<Vec<_>>();
        assert_eq!(names(&Ask::default())[..4], ["T3 Code", "Shared and drivers", "Windows", "Firefox"]);
        assert_eq!(names(&Ask { sort: Sort::Name, ..Default::default() })[0], "Firefox");
        assert_eq!(names(&Ask { turned: true, ..Default::default() }).last().unwrap(), "T3 Code");
        // All of them are at nothing here, so they stay in the order of their memory.
        assert_eq!(names(&Ask { sort: Sort::Processor, ..Default::default() })[0], "T3 Code");
    }

    #[test]
    fn found_by_name_file_or_number() {
        let s = snapshot();
        let h = history(&s);
        let look = |find: &str| {
            let ask = Ask { find: find.into(), ..Default::default() };
            let rows = rows(&s, &h, 1060, &ask, &fine());
            let first = rows.first().map(|r| r.name.clone());
            let inside = detail(&s, &h, 1060, &ask, first.as_deref(), &fine(), &Jobs::default()).map_or(vec![], |d| d.pieces.into_iter().map(|p| p.more).collect());
            (rows.len(), first.unwrap_or_default(), inside)
        };
        assert_eq!(look(" FIRE "), (1, "Firefox".into(), vec!["number 11".into(), "number 10".into()]));
        assert_eq!(look("node.exe"), (1, "T3 Code".into(), vec!["number 3".into()]));
        assert_eq!(look("20"), (1, "Windows".into(), vec!["number 20".into()]));
        assert_eq!(look("nothing like this").0, 0);
    }

    #[test]
    fn the_right_side_goes_from_the_app_to_a_chat_to_one_process() {
        let s = snapshot();
        let h = history(&s);
        let mut ask = Ask { app: Some("T3 Code".into()), ..Default::default() };
        let at = |ask: &Ask| detail(&s, &h, 1060, ask, None, &fine(), &Jobs::default()).unwrap();
        let whole = at(&ask);
        assert_eq!((whole.end.0.as_str(), whole.end.1, whole.keys.len()), ("Hold to end 2 Claude chats and Codex", 3, 4));
        assert_eq!(whole.then, "3.4 GB an hour ago");
        // Two chats with one name stay apart.
        let Some(Inside::Part(name, chat)) = whole.pieces[1].opens.clone() else { panic!("{:?}", whole.pieces[1]) };
        ask.part = Some((name, chat));
        let chat = at(&ask);
        assert_eq!((chat.end.0.as_str(), chat.keys.len(), chat.under.as_deref()), ("Hold to end this chat", 2, Some("T3 Code")));
        let Some(Inside::Process(key)) = chat.pieces[1].opens.clone() else { panic!() };
        ask.process = Some(key);
        assert_eq!((at(&ask).title.as_str(), at(&ask).keys), ("node.exe", vec![key]));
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
        let jobs = Jobs::read(crate::pc::jobs::tests::SAMPLE).unwrap();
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
        let d = at(&ask, &s, &jobs);
        assert_eq!((d.title.as_str(), d.under.as_deref(), d.root, d.end.0.as_str()), ("cargo test", Some(T3), Some(root), ""));
        assert_eq!(d.stop, "Stop cargo test? 1 process ends, and the chat goes on.");
        // Once it has finished, the page is back at the app.
        s.jobs.clear();
        assert_eq!(at(&ask, &s, &jobs).title, T3);
    }

    #[test]
    fn a_change_is_only_said_when_it_matters() {
        let (before, mut after) = (snapshot(), snapshot());
        after.apps[1].using.memory += 2 << 30;
        after.apps[0].using.memory -= 50 << 20;
        let mut h = history(&before);
        h.push(1060, &after);
        let r = rows(&after, &h, 1060, &Ask::default(), &fine());
        let of = |n: &str| r.iter().find(|r| r.name == n).unwrap().change.clone();
        assert_eq!((of("Firefox").as_str(), of("T3 Code").as_str()), ("+2.0 GB", ""));
    }
}
