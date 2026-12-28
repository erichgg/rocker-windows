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
pub const SHARED: &str = "Shared by all apps";
pub const SHARED_TIP: &str = "Windows' own core, drivers, open files kept in memory, and what apps share";

/// The parts of [`SHARED`].
const LEFT_OVER: [&str; 4] = [
    "Windows' core and drivers",
    "Open files, kept in memory",
    "Shared between apps, and what Windows doesn't split up",
    // Hundreds of small commands can start and end between two readings, and Windows only says the processor was busy.
    "Programs that ended since the last reading",
];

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
    /// What it's called in plain words: the service it runs, or what its file says it is. Empty when neither says anything.
    pub name: String,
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
    /// Which app it is. Two apps from different makers can have one name, and the name then says which it is.
    pub id: String,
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
    /// Most memory first. [`SHARED`] is one of them, and holds what no process accounts for.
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
    // How well the program that stands for each app fits it, and when it started.
    let mut stands: Vec<Option<(u8, std::cmp::Reverse<(i64, u32)>)>> = Vec::new();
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
        let process = Process { key: p.key, file: p.name.clone(), name: s.called, using, threads: p.threads, handles: p.handles };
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
        let at = match apps.iter().position(|a| a.id == s.id) {
            Some(i) => i,
            None => {
                stands.push(None);
                apps.push(App { id: s.id, name: s.app, kind: s.kind, using: Use::default(), largest: 0, program: None, parts: Vec::new() });
                apps.len() - 1
            }
        };
        let app = &mut apps[at];
        app.using.add(&using);
        app.largest = app.largest.max(p.memory);
        // The one that's called what the app is, and then the one that opened first. Never whichever came last in the list.
        let fits = s.program.as_deref().filter(|_| s.main).map(|path| (apps::fits(path, &app.name), std::cmp::Reverse((p.key.born, p.key.id))));
        if fits > stands[at] || app.program.is_none() {
            app.program = s.program.or(app.program.take());
            stands[at] = fits.max(stands[at]);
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
    let files = memory.files.min(used - all.memory - core);
    let interrupts = since.map_or(0.0, |(r, secs)| percent(raw.interrupts.saturating_sub(r.interrupts), secs)).min(processor - all.processor);
    let of = |memory, processor, graphics| Use { processes: 0, memory, processor, graphics, files: 0 };
    let rest = [
        (LEFT_OVER[0], of(core, interrupts, graphics - all.graphics)),
        (LEFT_OVER[1], of(files, 0.0, 0)),
        (LEFT_OVER[2], of(used - all.memory - core - files, 0.0, 0)),
        (LEFT_OVER[3], of(0, processor - all.processor - interrupts, 0)),
    ];
    let mut shared = App { id: SHARED.into(), name: SHARED.into(), kind: Kind::Shared, using: Use::default(), largest: 0, program: None, parts: Vec::new() };
    for (name, using) in rest.into_iter().filter(|r| r.1 != Use::default()) {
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

/// 7.8 GB, 543 MB, <1 MB, or 0.
pub fn size(bytes: u64) -> String {
    let mb = bytes as f64 / 1048576.0;
    match mb {
        m if m >= 1000.0 => format!("{:.1} GB", m / 1024.0),
        m if m >= 0.95 => format!("{m:.0} MB"),
        // It's open, so it has something.
        m if m > 0.0 => "<1 MB".into(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_apps_with_one_name_end_and_open_apart() {
        let raw = |id: u32| read::RawProcess { key: Key { id, born: i64::from(id) }, parent: 0, name: "l.exe".into(), cpu: 0, memory: 1 << 20, io: 0, threads: 1, handles: 1, session: 1 };
        let raw = Raw { processes: [1, 2, 3, 4].map(raw).into(), idle: 0, interrupts: 0 };
        let one = |id: &str, app: &str, path: &str| Sorted { main: true, program: Some(path.into()), ..Sorted::made(id, app) };
        let sorted = vec![
            one("a", "Launcher by A", "C:\\A\\launcher.exe"),
            one("b", "Launcher by B", "C:\\B\\launcher.exe"),
            one("a", "Launcher by A", "C:\\A\\updater.exe"),
            one("b", "Launcher by B", "C:\\B\\launcher.exe"),
        ];
        let memory = read::Memory { total: 1 << 30, used: 4 << 20, promised: 0, promise_limit: 0, core: 0, files: 0 };
        let now = add_up(&raw, None, &memory, None, sorted);
        let app = |id: &str| now.apps.iter().find(|a| a.id == id).unwrap();
        let ids = |id: &str| app(id).keys().iter().map(|k| k.id).collect::<Vec<_>>();
        assert_eq!((ids("a"), ids("b")), (vec![1, 3], vec![2, 4]));
        // Its own program stands for it, and not the last one in the list.
        assert_eq!(app("a").program.as_deref(), Some("C:\\A\\launcher.exe"));
        assert_eq!(app("b").program.as_deref(), Some("C:\\B\\launcher.exe"));
    }

    #[test]
    fn the_program_that_opened_first_stands_for_the_app() {
        // Windows gives low numbers out again, so the helper has the lower one and still came later.
        let raw = |id: u32, born: i64| read::RawProcess { key: Key { id, born }, parent: 0, name: "l.exe".into(), cpu: 0, memory: 1 << 20, io: 0, threads: 1, handles: 1, session: 1 };
        let one = |path: &str| Sorted { main: true, program: Some(path.into()), ..Sorted::made("a", "Launcher") };
        let memory = read::Memory { total: 1 << 30, used: 2 << 20, promised: 0, promise_limit: 0, core: 0, files: 0 };
        let (app, helper) = ("C:\\A\\launcher64.exe", "C:\\A\\launcherhelper.exe");
        assert_eq!(apps::fits(app, "Launcher"), apps::fits(helper, "Launcher"));
        for helper_first in [true, false] {
            let mut both = [(raw(4, 200), one(helper)), (raw(900, 100), one(app))];
            if !helper_first {
                both.reverse();
            }
            let (processes, sorted): (Vec<_>, Vec<_>) = both.into_iter().unzip();
            let now = add_up(&Raw { processes, idle: 0, interrupts: 0 }, None, &memory, None, sorted);
            assert_eq!(now.apps[0].program.as_deref(), Some(app));
        }
    }
}
