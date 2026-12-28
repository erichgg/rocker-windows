//! What this PC is doing, app by app. Everything here reads, except [`act`]. No administrator rights are needed.
//!
//! [`read`] asks Windows, [`apps`] sorts the processes into the apps a person would name, and [`Reader`] puts the two
//! together so that every column adds up to the PC's own total.

pub mod act;
pub mod apps;
pub mod card;
pub mod check;
#[cfg(not(feature = "released"))]
mod fixture;
pub mod history;
pub mod jobs;
pub mod read;
pub mod starts;
pub mod view;
pub mod warn;
pub mod watch;

use std::time::{Duration, Instant};

use crate::error::Result;
use apps::{Kind, Names, Sorted};
use card::Card;
use read::Raw;

/// Memory Windows can't pin on one app: its own core, drivers, pages apps share, and files not written to disk yet.
pub const SHARED: &str = "Shared and drivers";

/// What one app, or one part of it, is using. Processor is a share of the whole PC.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Use {
    pub processes: u32,
    pub memory: u64,
    pub processor: f32,
    pub graphics: u64,
    /// Bytes read and written a second. It counts cached files and pipes, so it can be higher than the drive's own speed.
    pub files: u64,
}

impl Use {
    fn add(&mut self, o: &Use) {
        self.processes += o.processes;
        self.memory += o.memory;
        self.processor += o.processor;
        self.graphics += o.graphics;
        self.files += o.files;
    }
}

/// One process, told apart from a later one with the same number by when it started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key {
    pub id: u32,
    pub born: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Process {
    pub key: Key,
    /// The file's name, such as `firefox.exe`.
    pub file: String,
    pub using: Use,
    pub threads: u32,
    pub handles: u32,
}

#[derive(Debug, Clone)]
pub struct Part {
    pub name: String,
    /// Whose chat it's for and in which project, when that's known.
    pub note: String,
    /// The first process of the agent chat it is, or of the job.
    pub chat: Option<Key>,
    /// The job it is, if it's one.
    pub job: Option<String>,
    pub using: Use,
    pub processes: Vec<Process>,
}

#[derive(Debug, Clone)]
pub struct App {
    pub name: String,
    pub kind: Kind,
    pub using: Use,
    /// The most memory any one of its processes has. A leak is nearly always in one process.
    pub largest: u64,
    /// The program to show the icon of, and to open again.
    pub program: Option<String>,
    /// Most memory first.
    pub parts: Vec<Part>,
}

impl App {
    pub fn keys(&self) -> Vec<Key> {
        self.parts.iter().flat_map(|p| &p.processes).map(|p| p.key).collect()
    }
}

#[derive(Debug, Clone, Default)]
pub struct Totals {
    pub memory: u64,
    pub memory_used: u64,
    /// What programs have asked for, and the most Windows can promise with the page file's help.
    pub promised: u64,
    pub promise_limit: u64,
    pub processor: f32,
    pub files: u64,
    pub processes: u32,
    pub threads: u32,
    /// Bytes a second, for the whole PC. Windows only splits this by app for an administrator.
    pub down: u64,
    pub up: u64,
    pub card: Option<card::State>,
}

/// A job and everything it started, whichever app that's counted under.
#[derive(Debug, Clone)]
pub struct AtWork {
    pub id: String,
    /// The first process of it.
    pub root: Key,
    /// The app its first process is counted under.
    pub app: String,
    pub using: Use,
    pub processes: Vec<Process>,
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub totals: Totals,
    pub jobs: Vec<AtWork>,
    /// Most memory first. "Shared and drivers" is one of them, and holds what no process accounts for.
    pub apps: Vec<App>,
}

/// Reads the PC again and again. Processor and file activity are since the last reading, so the first has none.
#[derive(Default)]
pub struct Reader {
    names: Names,
    last: Option<(Raw, Instant)>,
    network: Option<(u64, u64)>,
    card: Option<Card>,
    /// How long a reading may wait for a helper's answer. A page never does, and a command that reads twice can.
    pub patience: Duration,
}

impl Reader {
    /// `graphics` loads the graphics driver's library and Windows' counters, which the tray does without.
    pub fn new(graphics: bool) -> Reader {
        Reader { card: (graphics && !crate::fake::on()).then(Card::open).flatten(), ..Reader::default() }
    }

    /// For a page that has already been drawn once without it.
    pub fn open_card(&mut self) {
        if self.card.is_none() && !crate::fake::on() {
            self.card = Card::open();
        }
    }

    /// Start nothing, not even the small program that knows who started a shell's commands. For the self-check.
    pub fn no_helpers(&mut self) {
        self.names.alone = true;
    }

    /// What the chats and their jobs are called, from the next reading on.
    pub fn label(&mut self, labels: Vec<jobs::Label>) {
        self.names.labels = labels;
    }

    /// The processes from the last successful reading. Looking at these doesn't ask Windows again.
    pub fn last_processes(&self) -> &[read::RawProcess] {
        self.last.as_ref().map_or(&[], |(reading, _)| reading.processes.as_slice())
    }

    pub fn read(&mut self) -> Result<Snapshot> {
        #[cfg(not(feature = "released"))]
        if crate::fake::on() {
            return Ok(fixture::snapshot(&self.names.labels));
        }
        let (raw, now) = (read::processes()?, Instant::now());
        let memory = read::memory()?;
        let card = self.card.as_mut().and_then(Card::read);
        let sorted = self.names.sort(&raw.processes, self.patience);
        let since = self.last.as_ref().map(|(r, at)| (r, now.duration_since(*at).as_secs_f64()));
        let mut snapshot = add_up(&raw, since, &memory, card, sorted);
        let network = read::network();
        if let (Some(was), Some(is), Some((_, secs))) = (self.network, network, since) {
            let each = |a: u64, b: u64| (b.saturating_sub(a) as f64 / secs.max(0.001)) as u64;
            (snapshot.totals.down, snapshot.totals.up) = (each(was.0, is.0), each(was.1, is.1));
        }
        self.network = network;
        self.last = Some((raw, now));
        Ok(snapshot)
    }
}

fn add_up(raw: &Raw, since: Option<(&Raw, f64)>, memory: &read::Memory, card: Option<card::State>, sorted: Vec<Sorted>) -> Snapshot {
    let threads = read::threads() as f64;
    let percent = |time: u64, secs: f64| (time as f64 / 1e5 / secs.max(0.001) / threads) as f32;
    let before = |k: &Key| since.and_then(|(r, _)| r.processes.iter().find(|p| p.key == *k));
    // Looking each one up in a list of hundreds is slow, but both lists are in the same order, bar the few that came or went.
    let mut at = 0;
    let mut before = |k: &Key| {
        let list = &since?.0.processes;
        if let Some(i) = list[at.min(list.len())..].iter().take(32).position(|p| p.key == *k) {
            at += i + 1;
            return Some(&list[at - 1]);
        }
        before(k)
    };
    let mut apps: Vec<App> = Vec::new();
    let mut all = Use::default();
    let mut jobs: Vec<AtWork> = Vec::new();
    for (p, s) in raw.processes.iter().zip(sorted) {
        let was = before(&p.key);
        // A process that started since the last reading has done all it's done since then.
        let (cpu, io) = match (was, since) {
            (Some(w), _) => (p.cpu.saturating_sub(w.cpu), p.io.saturating_sub(w.io)),
            (None, Some(_)) => (p.cpu, p.io),
            (None, None) => (0, 0),
        };
        let secs = since.map_or(1.0, |s| s.1.max(0.001));
        let using = Use {
            processes: 1,
            memory: p.memory,
            processor: percent(cpu, secs),
            graphics: card.as_ref().and_then(|c| c.by_process.get(&p.key.id)).copied().unwrap_or(0),
            files: (io as f64 / secs) as u64,
        };
        all.add(&using);
        let process = Process { key: p.key, file: p.name.clone(), using, threads: p.threads, handles: p.handles };
        if let Some((id, root)) = s.started_by {
            let at = jobs.iter().position(|j| j.id == id).unwrap_or_else(|| {
                jobs.push(AtWork { id, root, app: String::new(), using: Use::default(), processes: Vec::new() });
                jobs.len() - 1
            });
            jobs[at].using.add(&using);
            jobs[at].processes.push(process.clone());
            if root == p.key {
                jobs[at].app = s.app.clone();
            }
        }
        let app = match apps.iter_mut().position(|a| a.name == s.app) {
            Some(i) => &mut apps[i],
            None => {
                apps.push(App { name: s.app, kind: s.kind, using: Use::default(), largest: 0, program: None, parts: Vec::new() });
                apps.last_mut().expect("just added")
            }
        };
        app.using.add(&using);
        app.largest = app.largest.max(p.memory);
        if app.program.is_none() || s.main {
            app.program = s.program.or(app.program.take());
        }
        let part = match app.parts.iter_mut().position(|x| x.name == s.part && x.chat == s.chat) {
            Some(i) => &mut app.parts[i],
            None => {
                app.parts.push(Part { name: s.part, note: s.note, chat: s.chat, job: s.job, using: Use::default(), processes: Vec::new() });
                app.parts.last_mut().expect("just added")
            }
        };
        part.using.add(&using);
        part.processes.push(process);
    }

    // Whatever's left over is real too: it's what no process accounts for. So the rows always add up to the total.
    let busy = since.map_or(0.0, |(r, secs)| 100.0 - percent(raw.idle.saturating_sub(r.idle), secs));
    let used = memory.used.max(all.memory);
    let graphics = card.as_ref().map_or(0, |c| c.used).max(all.graphics);
    let processor = busy.max(all.processor).min(100.0);
    let core = memory.core.min(used - all.memory);
    let interrupts = since.map_or(0.0, |(r, secs)| percent(raw.interrupts.saturating_sub(r.interrupts), secs)).min(processor - all.processor);
    let of = |memory, processor, graphics| Use { processes: 0, memory, processor, graphics, files: 0 };
    let rest = [
        ("Windows core and drivers", of(core, interrupts, graphics - all.graphics)),
        ("Shared between apps, or not written to disk yet", of(used - all.memory - core, 0.0, 0)),
        // Hundreds of small commands can start and end between two readings, and Windows only says the processor was busy.
        ("Programs that ended since the last reading", of(0, processor - all.processor - interrupts, 0)),
    ];
    let mut shared = App { name: SHARED.into(), kind: Kind::Shared, using: Use::default(), largest: 0, program: None, parts: Vec::new() };
    for (name, using) in rest {
        shared.using.add(&using);
        shared.parts.push(Part { name: name.into(), note: String::new(), chat: None, job: None, using, processes: Vec::new() });
    }
    apps.push(shared);
    apps.sort_by_key(|a| std::cmp::Reverse(a.using.memory));
    apps.iter_mut().for_each(|a| a.parts.sort_by_key(|p| std::cmp::Reverse(p.using.memory)));

    let mut card = card;
    if let Some(c) = &mut card {
        c.used = graphics;
        c.by_process.clear();
    }
    let totals = Totals {
        memory: memory.total,
        memory_used: used,
        promised: memory.promised,
        promise_limit: memory.promise_limit,
        processor,
        files: all.files,
        processes: all.processes,
        threads: raw.processes.iter().map(|p| p.threads).sum(),
        down: 0,
        up: 0,
        card,
    };
    Snapshot { totals, jobs, apps }
}

/// 7.8 GB, 543 MB, or 0.
pub fn size(bytes: u64) -> String {
    let mb = bytes as f64 / 1048576.0;
    match mb {
        m if m >= 1000.0 => format!("{:.1} GB", m / 1024.0),
        m if m >= 0.95 => format!("{m:.0} MB"),
        _ => "0".into(),
    }
}

/// 247 MB/s, 0.5 MB/s, or 0.
pub fn speed(bytes: u64) -> String {
    match bytes as f64 / 1048576.0 {
        m if m >= 10.0 => format!("{m:.0} MB/s"),
        m if m >= 0.05 => format!("{m:.1} MB/s"),
        _ => "0".into(),
    }
}

/// 24%, 0.3%, or 0%.
pub fn share(percent: f32) -> String {
    match percent {
        p if p >= 9.95 => format!("{p:.0}%"),
        p if p >= 0.05 => format!("{p:.1}%"),
        _ => "0%".into(),
    }
}
