//! Joins the This PC page to the numbers. One thread reads the PC once a second while the page is on screen, works out
//! what the page says, and hands it over whole. The window's own thread only lays it out and draws the pictures, so it
//! never waits for Windows. Anything that ends or opens something runs on a thread of its own.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use desk_control::error::{Error, Result};
use desk_control::fake;
use desk_control::pc::act::{self, Again};
use desk_control::pc::apps::Kind;
use desk_control::pc::history::{self, History};
use desk_control::pc::jobs::{Jobs, Load, how_long};
use desk_control::pc::view::{self, Ask, Cell, Detail, Inside, Metric, Picture, Range, Row, Sort};
use desk_control::pc::warn::{self, Verdict};
use desk_control::pc::watch::{self, Findings};
use desk_control::pc::{Key, Process, Reader, Snapshot, read, share, size, speed};
use desk_control::place;
use desk_control::takeover::{self, Takeover};
use rocker_theme::{graph, now};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel, Weak};

use crate::pc_paint;
use crate::rows::{capital, refresh};
use crate::{AppRow, BandLabel, DeskWindow, Fact, Figure, JobRow, LongRow, Pc, PieceRow, app_icon};

const EVERY: Duration = Duration::from_secs(1);
/// How long an app gets to close by itself before the page says it's still open.
const PATIENCE: Duration = Duration::from_secs(3);
/// How often the tool that knows the agents' jobs is asked. It takes a good part of a second of one core each time.
/// Every 5 seconds came to 0.4% of the PC, and the rest of the page takes 0.07% (26 Dec 2026).
#[cfg_attr(not(feature = "jobs"), allow(dead_code))]
const ASK_JOBS: Duration = Duration::from_secs(20);

// ---- what the two threads say to each other ----

enum Msg {
    /// The page is on screen, or it isn't.
    Seen(bool),
    /// Change what's asked for, and answer at once with the numbers there are.
    Ask(Box<dyn FnOnce(&mut Work) + Send>),
    Did(Did),
    Stop,
}

/// How something he asked for went.
enum Did {
    Ended { text: String, app: String, again: Option<Again> },
    /// It was asked to close, and it's still there.
    Asks { app: String, keys: Vec<Key> },
    Admin { text: String, keys: Vec<Key> },
    Said { text: String, bad: bool },
}

/// Everything the page shows, ready to lay out.
#[derive(Default, Clone)]
struct Shown {
    sentence: String,
    bad: bool,
    network: String,
    tabs: [String; 4],
    count: String,
    processes: String,
    rows: Vec<Row>,
    chosen: String,
    picture: Picture,
    /// Where each band's colour is in the theme's graph, so the theme can change under it.
    colours: Vec<usize>,
    minutes: f32,
    times: [String; 3],
    /// The end of the picture, as minutes or seconds since 1970, and how long it is.
    end: u32,
    ask: Ask,
    growing: Option<String>,
    detail: Option<Detail>,
    facts: Vec<(String, String)>,
    asks: bool,
    said: Option<(String, bool, &'static str)>,
    watch: Option<Findings>,
    jobs: Jobs,
    jobs_status: JobsStatus,
}

#[derive(Clone, Copy, Default)]
enum JobsStatus {
    #[default]
    Idle,
    #[cfg(any(feature = "jobs", test))]
    Loading,
    Ready,
    Unavailable,
}

fn queue_guidance(load: &Load) -> Vec<SharedString> {
    let mut lines = Vec::new();
    let known = |value: Option<f64>| value.filter(|n| n.is_finite() && *n >= 0.0);
    if let Some(profile) = load.profile.as_deref().filter(|s| !s.trim().is_empty()) {
        lines.push(format!("Queue profile: {profile}").into());
    }
    let capacity = [
        ("CPU", "threads", "after starts", load.cpu_after_starts(), load.keep_free_cpu_threads),
        ("VRAM", "GB", "after bookings", load.vram_after_bookings(), load.keep_free_vram_gb),
    ];
    for (name, unit, when, available, reserve) in capacity {
        let free = available.map(|n| {
            let amount = n.abs();
            let digits = if (amount * 10.0 - (amount * 10.0).round()).abs() > 0.00001 { 2 } else { 1 };
            let state = if n < 0.0 { "over capacity" } else { "free" };
            format!("{amount:.digits$} {unit} {state} {when}")
        });
        let reserve = known(reserve).map(|n| format!("keeps {n:.1} {unit} free"));
        let detail = [free, reserve].into_iter().flatten().collect::<Vec<_>>().join(" · ");
        if !detail.is_empty() {
            lines.push(format!("{name}: {detail}").into());
        }
    }
    let coming = known(load.coming_ram_gb).map(|n| format!("{n:.1} GB still booked by starting jobs"));
    let reserve = known(load.keep_free_ram_gb).map(|n| format!("keeps {n:.1} GB free"));
    let ram = [coming, reserve].into_iter().flatten().collect::<Vec<_>>().join(" · ");
    if !ram.is_empty() {
        lines.push(format!("RAM: {ram}").into());
    }
    if let Some(server) = &load.model_server {
        let usage = [
            server.processes.map(|n| if n == 1 { "1 process".into() } else { format!("{n} processes") }),
            known(server.cores).map(|n| format!("{n:.1} cores busy")),
            known(server.ram_gb).map(|n| format!("{n:.1} GB RAM")),
            known(server.vram_gb).map(|n| format!("{n:.1} GB VRAM")),
        ].into_iter().flatten().collect::<Vec<_>>().join(" · ");
        if !usage.is_empty() {
            lines.push(format!("Ollama: {usage}").into());
        }
    }
    if let Some(slots) = load.slots.as_ref().filter(|slots| !slots.is_empty()) {
        let estimates = slots.iter().map(|(class, count)| format!("{class} {count}")).collect::<Vec<_>>().join(" · ");
        lines.push(format!("Estimated slots: {estimates}").into());
    }
    if let Some(reasons) = &load.slot_reasons {
        lines.extend(reasons.iter().filter(|(_, reason)| !reason.trim().is_empty())
            .map(|(class, reason)| SharedString::from(format!("{class}: {reason}"))));
    }
    lines
}

// ---- the thread that reads ----

/// What the thread is given to start with.
struct Setup {
    home: PathBuf,
    watch_file: Option<PathBuf>,
    jobs_command: Vec<String>,
    tell: Sender<Msg>,
}

#[cfg_attr(not(feature = "jobs"), allow(dead_code))]
struct Work {
    ask: Ask,
    reader: Reader,
    now: Option<Snapshot>,
    history: History,
    /// The last two minutes, second by second. Only as old as the window.
    seconds: History,
    verdict: Verdict,
    judged: Option<Instant>,
    /// He picked how far back it goes, so it stays there.
    ranged: bool,
    colours: HashMap<String, usize>,
    asks: Option<(String, Vec<Key>)>,
    said: Option<(String, bool, &'static str)>,
    again: Option<Again>,
    admin: Vec<Key>,
    detail: Option<Detail>,
    watch_file: Option<PathBuf>,
    watch: Option<Findings>,
    jobs_command: Vec<String>,
    jobs: Jobs,
    jobs_answer: Option<read::Answer>,
    jobs_asked: Option<Instant>,
    jobs_view: bool,
    jobs_status: JobsStatus,
    home: PathBuf,
    tell: Sender<Msg>,
}

include!(concat!(env!("OUT_DIR"), "/graph-palette.rs"));

impl Work {
    fn new(setup: Setup) -> Work {
        Work {
            ask: Ask::default(),
            reader: Reader::new(false),
            now: None,
            history: History::default(),
            seconds: History::default(),
            verdict: Verdict::Fine { app: "Windows".into(), memory: 0 },
            judged: None,
            ranged: false,
            colours: HashMap::new(),
            asks: None,
            said: None,
            again: None,
            admin: Vec::new(),
            detail: None,
            watch_file: setup.watch_file,
            watch: None,
            jobs_command: setup.jobs_command,
            jobs: Jobs::default(),
            jobs_answer: None,
            jobs_asked: None,
            jobs_view: false,
            jobs_status: JobsStatus::Idle,
            home: setup.home,
            tell: setup.tell,
        }
    }

    /// Pick up what the jobs tool said, and ask it again. Nobody waits for it, and it's left alone while nothing on the page
    /// would show it.
    fn ask_jobs(&mut self) {
        if let Some(answer) = &self.jobs_answer {
            let received = match answer.output.try_recv() {
                Err(TryRecvError::Empty) => return,
                said => said.ok().and_then(|text| Jobs::read(&text)),
            };
            self.jobs_answer = None;
            let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_secs();
            if let Some(jobs) = received.filter(|next| self.jobs.accepts(next, now, ASK_JOBS.as_secs())) {
                self.jobs = jobs;
                self.jobs_status = JobsStatus::Ready;
                self.reader.label(self.jobs.labels());
            } else {
                self.jobs_status = JobsStatus::Unavailable;
                self.reader.label(Vec::new());
            }
        }
        // Only a build made with `--features jobs` has the code that starts it. See `jobs_command` in settings.rs.
        #[cfg(feature = "jobs")]
        {
            let shows = !self.ask.find.is_empty() || self.ask.job.is_some() || self.detail.as_ref().is_none_or(|d| d.kind == Kind::Agents);
            if !self.jobs_view && shows && self.jobs_asked.is_none_or(|t| t.elapsed() >= ASK_JOBS) {
                self.request_jobs();
            }
        }
    }

    fn cancel_jobs(&mut self) {
        if self.jobs_answer.take().is_some() {
            self.jobs_status = if self.jobs.has_snapshot() { JobsStatus::Ready } else { JobsStatus::Idle };
        }
    }

    fn request_jobs(&mut self) {
        #[cfg(feature = "jobs")]
        if self.jobs_answer.is_none() && let [program, words @ ..] = &self.jobs_command[..] {
            self.jobs_asked = Some(Instant::now());
            self.jobs_answer = read::answer(program, &words.iter().map(String::as_str).collect::<Vec<_>>());
            self.jobs_status = if self.jobs_answer.is_some() { JobsStatus::Loading } else { JobsStatus::Unavailable };
        }
    }

    fn look(&mut self) {
        self.ask_jobs();
        match self.reader.read() {
            Ok(mut now) => {
                if let Some((app, mb)) = fake::staged() {
                    pretend(&mut now, &app, mb << 20);
                }
                self.history.push(history::now(), &now);
                let second = history::seconds();
                self.seconds.push(second, &now);
                self.seconds.moments.retain(|m| m.minute + 65 >= second);
                // It goes through the whole day for every app, and its answer changes slowly.
                if self.judged.is_none_or(|at| at.elapsed() > Duration::from_secs(10)) {
                    self.verdict = warn::verdict(&now, &self.history);
                    self.judged = Some(Instant::now());
                    // It has been growing for hours, and an hour of it looks flat.
                    if matches!(self.verdict, Verdict::Leak { .. }) && !self.ranged {
                        self.ask.range = Range::Day;
                    }
                } else if let Verdict::Fine { app, memory } = &mut self.verdict
                    && let Some(most) = now.apps.iter().filter(|a| a.kind != Kind::Shared).max_by_key(|a| a.using.memory)
                {
                    (*app, *memory) = (most.name.clone(), most.using.memory);
                }
                self.now = Some(now);
            }
            Err(e) => self.said = Some((format!("Windows didn't answer: {e}"), true, "")),
        }
        // One that was asked to close, and has done it since.
        if let Some((app, keys)) = &self.asks {
            let left = self.now.as_ref().is_some_and(|n| n.apps.iter().any(|a| a.keys().iter().any(|k| keys.contains(k))));
            if !left {
                self.said = Some((format!("{app} closed"), false, if self.again.is_some() { "again" } else { "" }));
                self.asks = None;
            }
        }
    }

    fn colour(&mut self, name: &str, taken: &mut HashSet<usize>) -> usize {
        let had = self.colours.get(name).copied().filter(|c| !taken.contains(c));
        let own = PICKED.iter().position(|p| *p == name).filter(|c| !taken.contains(c));
        // Prefer colours without an app assignment when any are available.
        let next = || (PICKED.len()..graph::APPS).chain(0..PICKED.len()).find(|c| !taken.contains(c)).unwrap_or(0);
        let c = own.or(had).unwrap_or_else(next);
        taken.insert(c);
        self.colours.insert(name.into(), c);
        c
    }

    fn shown(&mut self) -> Option<Shown> {
        let now = self.now.take()?;
        let (history, end) = match self.ask.range {
            Range::Minute => (&self.seconds, history::seconds()),
            _ => (&self.history, history::now()),
        };
        let rows = view::rows(&now, history, end, &self.ask, &self.verdict);
        // The one that's chosen may be out of the list while he's looking for another.
        let mut ask = self.ask.clone();
        ask.app = ask.app.filter(|a| rows.iter().any(|r| r.name == *a));
        // What's wrong, or the biggest he can do something about.
        let first = rows.iter().find(|r| r.growing).or_else(|| rows.iter().find(|r| !matches!(r.kind, Kind::Shared | Kind::Windows))).or(rows.first());
        let detail = view::detail(&now, history, end, &ask, first.map(|r| r.name.as_str()), &self.verdict, &self.jobs);
        let picture = view::picture(&now, history, end, &self.ask);
        let mut taken = HashSet::new();
        // The ones with a colour of their own go first, so nothing else takes it.
        let mut order: Vec<usize> = (0..picture.bands.len()).collect();
        order.sort_by_key(|i| !PICKED.contains(&picture.bands[*i].name.as_str()));
        let mut colours = vec![graph::SMALLER; picture.bands.len()];
        for i in order {
            let b = &picture.bands[i];
            colours[i] = match (b.kind, &b.app) {
                (Some(Kind::Windows), _) => graph::WINDOWS,
                (Some(Kind::Shared), _) => graph::SHARED,
                (_, None) => graph::SMALLER,
                (_, Some(name)) => self.colour(name, &mut taken),
            };
        }
        let app = detail.as_ref().map(|d| d.under.clone().unwrap_or_else(|| d.title.clone())).unwrap_or_default();
        if self.ask.app.is_none() && self.ask.find.is_empty() && !app.is_empty() {
            self.ask.app = Some(app.clone()); // so it stays put when another one grows past it
        }
        let count = view::how_many(&now, &self.ask);
        let mut sentence = view::sentence(&now, self.ask.metric, &self.verdict);
        if fake::on() {
            sentence.insert_str(0, "Sample readings · ");
        }
        let shown = Shown {
            sentence,
            bad: self.verdict.is_bad(),
            network: view::network(&now),
            tabs: view::tabs(&now),
            count: format!("{count} app{}", if count == 1 { "" } else { "s" }),
            processes: if self.ask.find.trim().is_empty() { format!("{} processes", now.totals.processes) } else { "found".into() },
            chosen: app.clone(),
            minutes: match self.ask.range {
                Range::Minute => 60.0,
                r => r.length() as f32,
            },
            times: [3, 2, 1].map(|n| match self.ask.range {
                Range::Minute => format!("{} seconds ago", n * 15),
                r => read::clock((end - r.length() * n / 4) as u64 * 60),
            }),
            end,
            growing: matches!(self.verdict, Verdict::Leak { .. }).then(|| self.verdict.app().to_string()),
            facts: detail.as_ref().map(|d| d.process.as_ref().map_or_else(|| d.facts.clone(), facts)).unwrap_or_default(),
            asks: self.asks.as_ref().is_some_and(|(a, _)| *a == app),
            said: self.said.clone(),
            watch: self.watch.clone(),
            jobs: self.jobs.clone(),
            jobs_status: self.jobs_status,
            ask: self.ask.clone(),
            rows,
            picture,
            colours,
            detail: detail.clone(),
        };
        self.detail = detail;
        self.now = Some(now);
        Some(shown)
    }

    fn heard(&mut self, did: Did) {
        (self.asks, self.admin) = (None, Vec::new());
        self.judged = None;
        self.said = Some(match did {
            Did::Ended { text, app, again } => {
                if self.ask.app.as_deref() == Some(&app) {
                    (self.ask.part, self.ask.job, self.ask.process) = (None, None, None);
                }
                let way = if again.is_some() { "again" } else { "" };
                self.again = again;
                (text, false, way)
            }
            Did::Asks { app, keys } => {
                self.asks = Some((app, keys));
                self.said = None;
                return;
            }
            Did::Admin { text, keys } => {
                self.admin = keys;
                (text, true, "admin")
            }
            Did::Said { text, bad } => (text, bad, ""),
        });
        if self.said.as_ref().is_some_and(|s| s.0.is_empty()) {
            self.said = None;
        }
    }

    /// Do something to what's on the right, on a thread of its own.
    fn act(&mut self, what: &str) {
        let tell = self.tell.clone();
        let go = move |how: Box<dyn FnOnce() -> Result<Did> + Send>| {
            thread::spawn(move || {
                let did = how().unwrap_or_else(|e| Did::Said { text: capital(&e.to_string()), bad: true });
                let _ = tell.send(Msg::Did(did));
            });
        };
        let quiet = || Did::Said { text: String::new(), bad: false };
        match what {
            "again" => {
                let Some(again) = self.again.take() else { return };
                self.said = None;
                return go(Box::new(move || act::open_again(&again).map(|()| quiet())));
            }
            "admin" => {
                let keys = std::mem::take(&mut self.admin);
                self.said = None;
                return go(Box::new(move || end_as_admin(&keys)));
            }
            _ => {}
        }
        let Some(d) = self.detail.clone() else { return };
        let (app, before) = (d.under.clone().unwrap_or_else(|| d.title.clone()), self.memory_of(&d.keys));
        let again = if d.whole { act::again(d.program.as_deref(), &d.keys) } else { None };
        self.said = None;
        match what {
            "close" | "restart" => {
                self.again = again.clone();
                let reopen = what == "restart";
                go(Box::new(move || close(&d, app, before, again, reopen)));
            }
            "show" => {
                let Some((_, keys)) = self.asks.clone() else { return };
                if !act::show(&keys) {
                    self.said = Some((format!("{app} has no window to show. It may be by the clock"), false, ""));
                }
            }
            "end" => go(Box::new(move || end(&d, app, before, again))),
            "stop" => {
                let Some(root) = d.root else { return };
                go(Box::new(move || stop(&d, root, app, before)));
            }
            "folder" => {
                let program = d.process.as_ref().filter(|_| !fake::on()).and_then(|p| read::program(p.key.id, &read::drives())).or(d.program);
                if let Some(p) = program {
                    go(Box::new(move || act::open_folder(&p).map(|()| quiet())));
                }
            }
            _ => {}
        }
    }

    fn memory_of(&self, keys: &[Key]) -> u64 {
        let all = self.now.iter().flat_map(|n| &n.apps).flat_map(|a| &a.parts).flat_map(|p| &p.processes);
        all.filter(|p| keys.contains(&p.key)).map(|p| p.using.memory).sum()
    }
}

/// For looking at a leak or a full PC without having one. Only with the stand-ins.
fn pretend(now: &mut Snapshot, app: &str, has: u64) {
    let Some(a) = now.apps.iter_mut().find(|a| a.name == app) else { return };
    let more = has.saturating_sub(a.using.memory);
    a.using.memory += more;
    a.largest += more; // a leak is in one process
    if let Some(p) = a.parts.first_mut() {
        p.using.memory += more;
        p.processes.iter_mut().take(1).for_each(|x| x.using.memory += more);
    }
    now.totals.memory_used += more;
    now.apps.sort_by_key(|a| std::cmp::Reverse(a.using.memory));
}

fn close(d: &Detail, app: String, before: u64, again: Option<Again>, reopen: bool) -> Result<Did> {
    if act::close(&d.keys)? == 0 {
        return Ok(Did::Said { text: format!("{app} has no window to close. Hold to end stops it"), bad: false });
    }
    let until = Instant::now() + PATIENCE;
    while Instant::now() < until {
        if act::still_running(&d.keys)?.is_empty() {
            if let (true, Some(a)) = (reopen, &again) {
                act::open_again(a)?;
                return Ok(Did::Ended { text: format!("{app} closed and opened again, {} back", size(before)), app, again: None });
            }
            return Ok(Did::Ended { text: format!("{app} closed, {} back", size(before)), app, again });
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(Did::Asks { app, keys: act::still_running(&d.keys)? })
}

fn end(d: &Detail, app: String, before: u64, again: Option<Again>) -> Result<Did> {
    let done = act::end(&d.keys)?;
    if !done.admin.is_empty() {
        let n = done.admin.len();
        let text = if n == 1 { format!("Part of {} needs an administrator", d.title) } else { format!("{n} parts of {} need an administrator", d.title) };
        return Ok(Did::Admin { text, keys: done.admin });
    }
    if let Some((_, why)) = done.failed.first() {
        return Ok(Did::Said { text: format!("{} is still running: {why}", d.title), bad: true });
    }
    Ok(Did::Ended { text: format!("{} ended, {} back", d.title, size(before)), app, again })
}

fn stop(d: &Detail, root: Key, app: String, before: u64) -> Result<Did> {
    let Some(done) = act::stop_job(root)? else { return Ok(Did::Said { text: format!("{} had already finished", d.title), bad: false }) };
    if done.admin.is_empty() && done.failed.is_empty() {
        return Ok(Did::Ended { text: format!("{} stopped, {} back", d.title, size(before)), app, again: None });
    }
    Ok(Did::Said { text: format!("{} didn't stop. Part of it needs an administrator", d.title), bad: true })
}

/// Decision (26 Dec 2026): only a copy in Program Files asks Windows for administrator rights, or uses them. Windows'
/// question names this program, and any other copy is in a folder where it could have been swapped for another.
fn only_installed() -> Result<()> {
    if fake::folder().is_some() || place::protected() {
        return Ok(());
    }
    Err(Error::Refused("this copy isn't in Program Files, so it never asks for administrator rights. Install it with install.ps1".into()))
}

/// One Windows prompt, for a copy of this program that ends these and nothing else.
fn end_as_admin(keys: &[Key]) -> Result<Did> {
    only_installed()?;
    let me = std::env::current_exe().map_err(|e| Error::Invalid(e.to_string()))?;
    act::open(&me.to_string_lossy(), &format!("{END} {}", act::as_words(keys)), None, true)?;
    for _ in 0..50 {
        if act::still_running(keys)?.is_empty() {
            return Ok(Did::Said { text: "Ended".into(), bad: false });
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(Did::Said { text: "Windows won't let go of it, even for an administrator".into(), bad: true })
}

pub const END: &str = "--end-as-admin";

/// The copy that was started as administrator. It checks each process again, and it refuses Windows' own like the page does.
pub fn as_admin(words: &str) -> Result<()> {
    only_installed()?;
    let keys = act::from_words(words).ok_or_else(|| Error::Invalid("those aren't processes".into()))?;
    act::take_admin_rights();
    act::end(&keys).map(|_| ())
}

/// The starter that was installed beside this program. Without it there's nothing to switch on.
pub fn starter() -> Option<PathBuf> {
    let file = std::env::current_exe().ok()?.parent()?.join(takeover::STARTER);
    file.exists().then_some(file)
}

/// Whether Setup has the switch at all: the starter is there, and this copy may ask for an administrator.
pub fn can_take_over() -> bool {
    starter().is_some() && only_installed().is_ok()
}

/// As administrator: do it.
pub fn take_over(on: bool) -> Result<()> {
    only_installed()?;
    match (on, starter()) {
        (false, _) => Takeover::default().turn_off(),
        (true, Some(_)) => Takeover::default().turn_on(),
        (true, None) => Err(Error::NotFound(format!("{} isn't beside the program", takeover::STARTER))),
    }
}

/// Not as administrator: have Windows ask him, then wait until it's done.
pub fn ask_to_take_over(on: bool) -> Result<()> {
    let want = if on { takeover::State::On } else { takeover::State::Off };
    if let Some(folder) = fake::folder() {
        let file = folder.join("takeover.txt");
        let _ = if on { std::fs::write(file, "") } else { std::fs::remove_file(file) };
        return Ok(());
    }
    only_installed()?;
    if let takeover::State::Other(text) = Takeover::default().state()? {
        return Err(Error::Refused(format!("another program already opens in place of Task Manager: {text}")));
    }
    let me = std::env::current_exe().map_err(|e| Error::Invalid(e.to_string()))?;
    act::open(&me.to_string_lossy(), if on { "--takeover on" } else { "--takeover off" }, None, true)?;
    for _ in 0..100 {
        if Takeover::default().state()? == want {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err(Error::Timeout("nothing changed. The log beside the program says why".into()))
}

fn facts(p: &Process) -> Vec<(String, String)> {
    let mut list = vec![
        ("Memory", size(p.using.memory)),
        ("Processor", share(p.using.processor)),
        ("Files", speed(p.using.files)),
        ("Number", p.key.id.to_string()),
        ("Started", read::when(p.key.born)),
        ("Inside it", format!("{} threads, {} handles", p.threads, p.handles)),
    ];
    if p.using.graphics > 0 {
        list.insert(2, ("Graphics", size(p.using.graphics)));
    }
    if !fake::on() && let Some(path) = read::program(p.key.id, &read::drives()) {
        list.push(("Program", path));
    }
    list.into_iter().map(|(a, b)| (a.into(), b)).collect()
}

fn work(setup: Setup, inbox: Receiver<Msg>, out: Out) {
    let mut w = Work::new(setup);
    // The first reading has nothing to compare with, so the processor and the files wait for the second.
    let started = Instant::now();
    w.history = History::load(&w.home);
    w.look();
    let (mut seen, mut next) = (true, started + Duration::from_millis(120));
    let mut first = true;
    loop {
        let wait = if seen { next.saturating_duration_since(Instant::now()) } else { Duration::from_secs(3600) };
        let mut again = false;
        match inbox.recv_timeout(wait) {
            Err(RecvTimeoutError::Timeout) if seen => {
                w.look();
                next = Instant::now() + EVERY;
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) | Ok(Msg::Stop) => return,
            Ok(Msg::Seen(is)) => {
                if !is {
                    w.cancel_jobs();
                }
                if is && !seen {
                    // The tray went on writing while nobody was looking.
                    (w.history, w.judged) = (History::load(&w.home), None);
                    if w.jobs_view {
                        w.request_jobs();
                    }
                    w.look();
                    (next, again) = (Instant::now() + Duration::from_millis(300), true);
                }
                seen = is;
                if !again {
                    continue;
                }
            }
            Ok(Msg::Ask(how)) => how(&mut w),
            Ok(Msg::Did(did)) => {
                w.heard(did);
                w.look();
            }
        }
        if let Some(file) = &w.watch_file {
            w.watch = watch::read(file);
        }
        if let Some(shown) = w.shown() {
            let programs: Vec<String> = shown.rows.iter().filter_map(|r| r.program.clone()).collect();
            out.put(shown);
            if first {
                // Loading the graphics driver's library takes longer than everything else here, so it waits until there's a page.
                w.reader.open_card();
                (first, next) = (false, Instant::now() + Duration::from_millis(200));
            }
            for p in programs {
                out.icon(p);
            }
        }
    }
}

/// Where the reading thread leaves things for the window's thread. The first page is ready before the window is.
#[derive(Clone)]
struct Out {
    shown: Arc<Mutex<Option<Shown>>>,
    ui: Arc<Mutex<Option<Weak<DeskWindow>>>>,
    icons: Arc<Mutex<HashSet<String>>>,
}

impl Out {
    fn put(&self, shown: Shown) {
        *self.shown.lock().expect("nothing panics holding it") = Some(shown);
        let Some(ui) = self.ui.lock().expect("nothing panics holding it").clone() else { return };
        let _ = ui.upgrade_in_event_loop(|ui| with(|t| t.take(&ui)));
    }

    /// An app's picture, once each.
    fn icon(&self, program: String) {
        let ui = self.ui.lock().expect("nothing panics holding it").clone();
        let Some(ui) = ui else { return };
        if !self.icons.lock().expect("nothing panics holding it").insert(program.clone()) {
            return;
        }
        if let Some(pixels) = app_icon::of(&program) {
            let _ = ui.upgrade_in_event_loop(move |ui| {
                with(|t| {
                    t.icons.borrow_mut().insert(program, pixels);
                    t.lay_out(&ui);
                })
            });
        }
    }
}

// ---- the window's side ----

thread_local! {
    static PAGE: RefCell<Option<Rc<ThisPc>>> = const { RefCell::new(None) };
}

fn with(what: impl FnOnce(&ThisPc)) {
    if let Some(page) = PAGE.with(|p| p.borrow().clone()) {
        what(&page);
    }
}

pub struct ThisPc {
    tell: Sender<Msg>,
    out: Out,
    worker: RefCell<Option<thread::JoinHandle<()>>>,
    now: RefCell<Rc<Shown>>,
    icons: RefCell<HashMap<String, app_icon::Pixels>>,
    sized: RefCell<HashMap<(String, usize), Image>>,
    /// Which of the watch page's list is chosen.
    long: std::cell::Cell<usize>,
    seen: RefCell<bool>,
    has_jobs: bool,
}

impl ThisPc {
    /// Starts reading at once, so there's something to show by the time there's a window.
    pub fn start(home: PathBuf, watch_file: Option<PathBuf>, jobs_command: Vec<String>, seen: bool) -> Rc<ThisPc> {
        let (tell, inbox) = channel();
        let out = Out { shown: Arc::default(), ui: Arc::default(), icons: Arc::default() };
        let has_jobs = cfg!(feature = "jobs") && !jobs_command.is_empty();
        let setup = Setup { home, watch_file, jobs_command, tell: tell.clone() };
        let page = ThisPc {
            tell,
            out: out.clone(),
            worker: RefCell::default(),
            now: RefCell::default(),
            icons: RefCell::default(),
            sized: RefCell::default(),
            long: std::cell::Cell::new(0),
            seen: RefCell::new(seen),
            has_jobs,
        };
        let page = Rc::new(page);
        if seen {
            page.begin(setup, inbox);
        } else {
            LATER.with(|l| *l.borrow_mut() = Some((setup, inbox)));
        }
        PAGE.with(|p| *p.borrow_mut() = Some(page.clone()));
        page
    }

    fn begin(&self, setup: Setup, inbox: Receiver<Msg>) {
        let out = self.out.clone();
        *self.worker.borrow_mut() = Some(thread::spawn(move || work(setup, inbox, out)));
    }

    pub fn finish(&self) {
        let _ = self.tell.send(Msg::Stop);
        if let Some(w) = self.worker.borrow_mut().take() {
            let _ = w.join();
        }
    }

    /// Nothing is read while nobody can see it. The thread itself only starts the first time somebody can.
    pub fn seen(&self, is: bool) {
        if self.seen.replace(is) == is {
            return;
        }
        if is && let Some((setup, inbox)) = LATER.with(|l| l.borrow_mut().take()) {
            return self.begin(setup, inbox);
        }
        let _ = self.tell.send(Msg::Seen(is));
    }

    fn ask(&self, how: impl FnOnce(&mut Work) + Send + 'static) {
        let _ = self.tell.send(Msg::Ask(Box::new(how)));
    }

    /// Give the first numbers a moment to arrive, so the window doesn't open empty and fill in after. On a PC too busy to
    /// answer in time, it opens anyway.
    pub fn first(&self, ui: &DeskWindow) {
        let until = Instant::now() + Duration::from_millis(250);
        while self.now.borrow().sentence.is_empty() && Instant::now() < until {
            thread::sleep(Duration::from_millis(3));
            self.take(ui);
        }
    }

    /// The newest page there is.
    fn take(&self, ui: &DeskWindow) {
        if let Some(shown) = self.out.shown.lock().expect("nothing panics holding it").take() {
            *self.now.borrow_mut() = Rc::new(shown);
            self.lay_out(ui);
        }
    }

    fn lay_out(&self, ui: &DeskWindow) {
        let s = self.now.borrow().clone();
        if s.sentence.is_empty() {
            return;
        }
        let pc = ui.global::<Pc>();
        if pc.get_page() == "jobs" {
            Self::lay_out_jobs(&pc, &s);
            return;
        }
        pc.set_sentence(s.sentence.as_str().into());
        pc.set_bad(s.bad);
        pc.set_network(s.network.as_str().into());
        fill(pc.get_tabs(), s.tabs.iter().map(SharedString::from).collect(), |m| pc.set_tabs(m));
        pc.set_metric(Metric::ALL.iter().position(|m| *m == s.ask.metric).unwrap_or(0) as i32);
        pc.set_range(s.ask.range as i32);
        pc.set_note(s.picture.note.as_str().into());
        fill(pc.get_times(), s.times.iter().map(SharedString::from).collect(), |m| pc.set_times(m));
        pc.set_count(s.count.as_str().into());
        pc.set_processes(s.processes.as_str().into());
        pc.set_sort(s.ask.sort as i32);
        pc.set_turned(s.ask.turned);

        let bands = s.picture.bands.iter().zip(&s.colours).map(|(b, colour)| BandLabel {
            name: b.name.as_str().into(),
            now: b.now.as_str().into(),
            colour: *colour as i32,
            chosen: b.app.as_deref() == Some(&s.chosen),
            app: b.app.is_some() && b.now != "Closed",
            growing: b.app.is_some() && b.app == s.growing,
        });
        fill(pc.get_bands(), bands.collect(), |m| pc.set_bands(m));
        let rows = s.rows.iter().map(|r| AppRow {
            name: r.name.as_str().into(),
            program: r.program.as_deref().unwrap_or("").into(),
            plain: self.plain(r.kind, r.program.as_deref()).into(),
            memory: figure(&r.cells[0]),
            processor: figure(&r.cells[1]),
            graphics: figure(&r.cells[2]),
            files: figure(&r.cells[3]),
            bar: r.bar,
            grey: !matches!(r.kind, Kind::App | Kind::Agents),
            change: r.change.as_str().into(),
            growing: r.growing,
            chosen: r.name == s.chosen,
        });
        fill(pc.get_rows(), rows.collect(), |m| pc.set_rows(m));
        let most = (s.rows.len() as i32 - pc.get_fit()).max(0);
        pc.set_from(pc.get_from().min(most));
        self.lay_out_right(&pc, &s);
        let (said, bad, way) = s.said.clone().unwrap_or_default();
        pc.set_said(said.into());
        pc.set_said_bad(bad);
        pc.set_said_way(way.into());
        pc.set_has_watch(s.watch.is_some());
        pc.set_finds(s.watch.as_ref().map_or(0, |w| w.open.len() as i32));
        pc.set_version(pc.get_version() + 1);
    }

    fn lay_out_jobs(pc: &Pc, s: &Shown) {
        let known = |n: Option<f64>| n.filter(|n| n.is_finite() && *n >= 0.0);
        let gb = |n| known(n).map_or_else(|| "—".into(), |n| format!("{n:.1} GB"));
        let rows: Vec<JobRow> = s.jobs.jobs.iter().filter(|j| j.runs() || j.waits()).map(|j| {
            let running = j.runs();
            let cpu = known(j.cores.filter(|_| running)).map(|n| format!("CPU {n:.1} cores busy"));
            let used = known(j.vram_gb.filter(|_| running)).map(|n| format!("{n:.1} GB used"));
            let booked = known(j.asked_vram_gb).map(|n| {
                let state = if running { "booked" } else { "requested" };
                format!("{n:.1} GB {state}")
            });
            let vram = [used, booked].into_iter().flatten().collect::<Vec<_>>().join(" · ");
            JobRow {
                id: j.id.as_str().into(),
                name: j.name().into(),
                state: if j.paused() { "Paused" } else if running { "Running" } else { "Waiting" }.into(),
                paused: j.paused(),
                ram: gb(j.ram_gb.filter(|_| running)).into(),
                booked: gb(j.asked_gb).into(),
                elapsed: j.age().unwrap_or_else(|| "—".into()).into(),
                reason: j.wait_reason().unwrap_or("").into(),
                owner: j.whose().into(),
                position: j.position().map_or_else(SharedString::new, |p| format!(" · Place {p} in line").into()),
                memory: j.memory_detail().into(),
                cpu: cpu.unwrap_or_default().into(),
                vram: if vram.is_empty() { SharedString::new() } else { format!("VRAM {vram}").into() },
                waiting: j.waits(),
            }
        }).collect();
        let counts = (rows.len() as i32, rows.iter().filter(|j| j.waiting).count() as i32);
        let paused = rows.iter().filter(|j| j.paused).count() as i32;
        pc.set_jobs_known(s.jobs.has_snapshot());
        pc.set_jobs_paused(paused);
        pc.set_jobs_running(counts.0 - counts.1 - paused);
        pc.set_jobs_waiting(counts.1);
        pc.set_jobs_memory(s.jobs.pc.memory().map_or_else(|| "—".into(), |(used, total)| format!("{used:.1} / {total:.1} GB")).into());
        let load = &s.jobs.pc;
        let cpu = [
            load.cpu_utilization().map(|pct| format!("{pct:.1}% busy")),
            load.busy_cores().map(|(busy, total)| format!("~{busy:.1} / {total} cores busy")),
        ];
        let gpu = [
            load.gpu_utilization().map(|pct| format!("{pct:.0}% busy")),
            load.vram().map(|(used, total)| format!("{used:.1} / {total:.1} GB VRAM")),
            load.gpu_temp_c.filter(|n| n.is_finite()).map(|n| format!("{n:.0} °C")),
        ];
        let usage = |items: &[Option<String>]| -> SharedString {
            let text = items.iter().flatten().map(String::as_str).collect::<Vec<_>>().join(" · ");
            if text.is_empty() { "—".into() } else { text.into() }
        };
        pc.set_jobs_cpu(usage(&cpu));
        pc.set_jobs_gpu(usage(&gpu));
        fill(pc.get_jobs_guidance(), queue_guidance(load), |rows| pc.set_jobs_guidance(rows));
        pc.set_jobs_summary(s.jobs.line.as_deref().unwrap_or("").into());
        let age = s.jobs.at.and_then(|at| {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
            Some(how_long(now.checked_sub(at)? as i64))
        });
        #[cfg(any(feature = "jobs", test))]
        pc.set_jobs_busy(matches!(s.jobs_status, JobsStatus::Loading));
        let note = match s.jobs_status {
            JobsStatus::Idle => "Waiting for the queue".into(),
            #[cfg(any(feature = "jobs", test))]
            JobsStatus::Loading => "Reading queue…".into(),
            JobsStatus::Unavailable if s.jobs.has_snapshot() => age.map_or_else(
                || "Refresh failed. Showing the last snapshot.".into(),
                |age| format!("Refresh failed. Last update {age} ago."),
            ),
            JobsStatus::Unavailable => "The queue could not be read.".into(),
            JobsStatus::Ready => age.map_or_else(|| "Snapshot time unavailable".into(), |age| format!("Updated {age} ago")),
        };
        pc.set_jobs_note(note.into());
        pc.set_jobs_bad(matches!(s.jobs_status, JobsStatus::Unavailable));
        pc.set_jobs_empty(matches!(s.jobs_status, JobsStatus::Ready) && rows.is_empty());
        let selected = pc.get_jobs_chosen();
        if !rows.iter().any(|j| j.id == selected) {
            pc.set_jobs_chosen(rows.first().map_or_else(SharedString::new, |j| j.id.clone()));
            pc.set_jobs_first(0);
        }
        let last_page = (counts.0 - pc.get_jobs_fit()).max(0);
        pc.set_jobs_first(pc.get_jobs_first().min(last_page));
        fill(pc.get_jobs_rows(), rows, |m| pc.set_jobs_rows(m));
    }

    fn lay_out_right(&self, pc: &Pc, s: &Shown) {
        let words: fn(&[(String, String)]) -> Vec<Fact> = |l| l.iter().map(|(n, v)| Fact { name: n.as_str().into(), value: v.as_str().into() }).collect();
        // Everything that only belongs to an app goes back to nothing first.
        let clear = |title: &str| {
            pc.set_title(title.into());
            pc.set_under("".into());
            pc.set_status("".into());
            pc.set_instead("".into());
            pc.set_words("".into());
            (pc.set_can_close(false), pc.set_asks(false), pc.set_has_folder(false), pc.set_has_line(false));
            pc.set_end_text("".into());
        };
        let mut facts = Vec::new();
        let mut pieces = Vec::new();
        match pc.get_page().as_str() {
            "watch" => {
                let none = Findings::default();
                let w = s.watch.as_ref().unwrap_or(&none);
                let chosen = self.long.get().min(w.open.len().saturating_sub(1));
                let rows = w.open.iter().enumerate().map(|(i, f)| LongRow {
                    name: f.text.as_str().into(),
                    more: f.since.as_str().into(),
                    chosen: i == chosen,
                });
                fill(pc.get_long(), rows.collect(), |m| pc.set_long(m));
                pc.set_long_note(if w.open.is_empty() { format!("Nothing open. {}", w.checked) } else { w.checked.clone() }.into());
                clear("");
                if let Some(f) = w.open.get(chosen) {
                    pc.set_title(f.about.as_str().into());
                    pc.set_program("".into());
                    pc.set_plain("app".into());
                    pc.set_words(f.whole.as_str().into());
                    pc.set_has_folder(f.folder.is_some());
                }
            }
            _ => {
                let Some(d) = &s.detail else { return clear("") };
                clear(&d.title);
                pc.set_under(d.under.as_deref().unwrap_or("").into());
                pc.set_program(d.program.as_deref().unwrap_or("").into());
                pc.set_plain(self.plain(d.kind, d.program.as_deref()).into());
                if d.under.is_none() {
                    let (status, tip, icon) = match d.kind {
                        Kind::Agents if d.end.1 > 1 => ("Agents running", "Ending it stops every chat", "bot"),
                        Kind::Windows | Kind::Shared => ("Part of Windows", "Can't be ended from here", "lock"),
                        _ => ("", "", ""),
                    };
                    (pc.set_status(status.into()), pc.set_status_tip(tip.into()), pc.set_status_icon(icon.into()));
                }
                pc.set_instead(d.instead.into());
                let mine = matches!(d.kind, Kind::App | Kind::Agents);
                pc.set_can_close(d.whole && mine);
                let tip = match d.kind {
                    Kind::Agents => "Same as its own X. It decides what happens to its chats",
                    _ => "Same as its own X, so it can still ask you to save",
                };
                pc.set_close_tip(tip.into());
                pc.set_growing(d.growing);
                pc.set_asks(s.asks && d.whole);
                pc.set_stop_text(d.stop.as_str().into());
                pc.set_end_text(d.end.0.as_str().into());
                pc.set_end_seconds(d.end.1 as i32);
                let tip = match (d.kind, d.end.1) {
                    (Kind::Left, _) => "Hold for 1 second. A chat may still be waiting on one of these",
                    (_, 1) => "Hold for 1 second. Unsaved work is lost",
                    _ => "Hold for 3 seconds. Stops all its chats, and unsaved work is lost",
                };
                pc.set_end_tip(tip.into());
                pc.set_has_folder(d.program.is_some() && d.kind != Kind::Shared && d.kind != Kind::Left);
                pc.set_has_line(d.line.len() > 1);
                pc.set_then(d.then.as_str().into());
                pc.set_now(d.now.as_str().into());
                facts = words(&s.facts);
                pieces = d.pieces.clone();
            }
        }
        let pieces = pieces.iter().map(|p| PieceRow {
            name: p.name.as_str().into(),
            more: p.more.as_str().into(),
            memory: figure(&p.cells[0]),
            processor: figure(&p.cells[1]),
            files: figure(&p.cells[2]),
            opens: p.opens.is_some(),
        });
        fill(pc.get_pieces(), pieces.collect(), |m| pc.set_pieces(m));
        fill(pc.get_facts(), facts, |m| pc.set_facts(m));
    }

    /// "" when the app has a picture of its own, and otherwise which plain one to show.
    fn plain(&self, kind: Kind, program: Option<&str>) -> &'static str {
        match program {
            _ if kind == Kind::Shared => "lock",
            Some(p) if self.icons.borrow().contains_key(p) => "",
            _ if kind == Kind::Windows => "lock",
            _ => "app",
        }
    }

    pub fn connect(self: &Rc<Self>, ui: &DeskWindow, save_share: impl Fn(f32) + 'static) {
        let pc = ui.global::<Pc>();
        pc.set_has_jobs(self.has_jobs);
        *self.out.ui.lock().expect("nothing panics holding it") = Some(ui.as_weak());
        self.take(ui);
        let scale = {
            let ui = ui.as_weak();
            move || ui.upgrade().map_or(1.0, |ui| ui.window().scale_factor())
        };
        let pixels = {
            let scale = scale.clone();
            move |v: f32| (v * scale()).round().clamp(1.0, 8000.0) as usize
        };

        /// Hand a callback this page and its arguments.
        macro_rules! on {
            ($set:ident, |$t:ident $(, $arg:ident)*| $body:expr) => {{
                let page = self.clone();
                pc.$set(move |$($arg),*| {
                    let $t = &page;
                    $body
                });
            }};
        }
        let (px, sc) = (pixels.clone(), scale.clone());
        on!(on_picture, |t, w, h, _version| {
            let s = t.now.borrow().clone();
            let chosen = s.picture.bands.iter().position(|b| b.app.as_deref() == Some(&s.chosen));
            pc_paint::stack(&s.picture, &s.colours, &now().colours, chosen, s.minutes, px(w), px(h), sc())
        });
        on!(on_label_at, |t, i, room, _version| labels(&pc_paint::middles(&t.now.borrow().picture), room).get(i as usize).copied().unwrap_or(0.0));
        let (px, sc) = (pixels.clone(), scale.clone());
        on!(on_line, |t, i, w, h, _version| {
            let s = t.now.borrow().clone();
            s.rows.get(i as usize).map_or_else(Image::default, |r| {
                let (colour, thick) = if r.growing { (now().colours.bad, 2.4) } else { (now().colours.soft, 1.6) };
                pc_paint::line(&r.line, colour, thick * sc(), false, px(w), px(h))
            })
        });
        let (px, sc) = (pixels.clone(), scale.clone());
        on!(on_big_line, |t, w, h, _version| {
            let s = t.now.borrow().clone();
            s.detail.as_ref().map_or_else(Image::default, |d| pc_paint::line(&d.line, if d.growing { now().colours.bad } else { now().colours.soft }, 2.0 * sc(), true, px(w), px(h)))
        });
        let px = pixels.clone();
        on!(on_app_icon, |t, program, size, _version| {
            let key = (program.to_string(), px(size));
            if let Some(i) = t.sized.borrow().get(&key) {
                return i.clone();
            }
            let Some(image) = t.icons.borrow().get(program.as_str()).map(|p| shrunk(p, key.1)) else { return Image::default() };
            t.sized.borrow_mut().insert(key, image.clone());
            image
        });

        let look = ui.as_weak();
        on!(on_pointed, |t, x, y| {
            let Some(ui) = look.upgrade() else { return };
            let s = t.now.borrow().clone();
            let text = if x < 0.0 { None } else { told(&s, x, y) };
            ui.global::<Pc>().set_pointed_text(text.unwrap_or_default().into());
        });
        on!(on_picked_at, |t, x, y| {
            let s = t.now.borrow().clone();
            let band = pc_paint::at(&s.picture, s.minutes, x, y).0.map(|b| &s.picture.bands[b]);
            if let Some(b) = band.filter(|b| b.app.is_some() && b.now != "Closed") {
                t.choose(b.name.clone());
            }
        });
        on!(on_chosen, |t, name| t.choose(name.into()));
        on!(on_step, |t, by| t.step(by));
        on!(on_metric_picked, |t, n| {
            let metric = Metric::ALL[n.clamp(0, 3) as usize];
            t.go("apps");
            t.ask(move |w| {
                w.ask.metric = metric;
                // Nothing keeps the graphics card's past, so an hour of it is a blank page. A minute fills in as he watches.
                if !w.ranged {
                    w.ask.range = if metric == Metric::Graphics { Range::Minute } else { Range::Hour };
                }
                w.ask.sort = [Sort::Memory, Sort::Processor, Sort::Graphics, Sort::Files][n.clamp(0, 3) as usize];
                w.ask.turned = false;
            });
            t.to_top();
        });
        on!(on_range_picked, |t, n| t.ask(move |w| (w.ask.range, w.ranged) = ([Range::Minute, Range::Hour, Range::Day][n.clamp(0, 2) as usize], true)));
        on!(on_sort_picked, |t, n| {
            t.ask(move |w| {
                let sort = [Sort::Name, Sort::Memory, Sort::Processor, Sort::Graphics, Sort::Files][n.clamp(0, 4) as usize];
                w.ask.turned = w.ask.sort == sort && !w.ask.turned;
                w.ask.sort = sort;
            });
            t.to_top();
        });
        on!(on_find_changed, |t, text| {
            let text = text.to_string();
            t.ask(move |w| w.ask.find = text);
            t.to_top();
        });
        on!(on_open_piece, |t, n| {
            let opens = t.now.borrow().detail.as_ref().and_then(|d| d.pieces.get(n as usize)).and_then(|p| p.opens.clone());
            let app = t.now.borrow().chosen.clone();
            t.ask(move |w| {
                w.ask.app = Some(app);
                match opens {
                    Some(Inside::Part(name, chat)) => w.ask.part = Some((name, chat)),
                    Some(Inside::Job(id)) => w.ask.job = Some(id),
                    Some(Inside::Process(key)) => w.ask.process = Some(key),
                    None => {}
                }
            });
            t.ui(|pc| (pc.set_pieces_from(0), pc.set_stopping(false)));
        });
        on!(on_back, |t| {
            t.ask(|w| {
                if w.ask.process.take().is_none() && w.ask.job.take().is_none() {
                    w.ask.part = None;
                }
            });
            t.ui(|pc| (pc.set_pieces_from(0), pc.set_stopping(false)));
        });
        on!(on_do, |t, what| t.act(&what));
        on!(on_said_done, |t| t.ask(|w| w.said = None));
        on!(on_page_picked, |t, page| {
            t.go(&page);
        });
        on!(on_jobs_refresh, |t| {
            if *t.seen.borrow() && t.page() == "jobs" {
                t.ask(Work::request_jobs);
            }
        });
        on!(on_long_chosen, |t, n| {
            t.long.set(n.max(0) as usize);
            t.again();
        });
        on!(on_run, |t, line, admin| {
            let (line, tell) = (line.to_string(), t.tell.clone());
            t.ui(|pc| pc.set_running(false));
            thread::spawn(move || {
                let (text, bad) = act::run(&line, admin).err().map_or((String::new(), false), |e| (capital(&e.to_string()), true));
                let _ = tell.send(Msg::Did(Did::Said { text, bad }));
            });
        });
        pc.on_share_set(save_share);
    }

    fn ui<T>(&self, what: impl FnOnce(&Pc) -> T) {
        let ui = self.out.ui.lock().expect("nothing panics holding it").clone();
        if let Some(ui) = ui.and_then(|u| u.upgrade()) {
            what(&ui.global::<Pc>());
        }
    }

    fn again(&self) {
        let ui = self.out.ui.lock().expect("nothing panics holding it").clone();
        if let Some(ui) = ui.and_then(|u| u.upgrade()) {
            self.lay_out(&ui);
        }
    }

    pub fn show_jobs(&self) {
        if self.has_jobs {
            self.go("jobs");
        }
    }

    fn go(&self, page: &str) {
        let jobs = page == "jobs";
        if jobs && !self.has_jobs {
            return;
        }
        self.ui(|pc| {
            pc.set_page(page.into());
            pc.set_long_from(0);
        });
        let seen = *self.seen.borrow();
        self.ask(move |work| {
            if work.jobs_view && !jobs {
                work.cancel_jobs();
            }
            work.jobs_view = jobs;
            if jobs && seen {
                work.request_jobs();
            }
        });
        self.again();
    }

    fn to_top(&self) {
        self.ui(|pc| {
            pc.set_from(0);
            pc.set_pieces_from(0);
        });
    }

    fn choose(&self, name: String) {
        self.ask(move |w| {
            w.ask.app = Some(name);
            (w.ask.part, w.ask.job, w.ask.process) = (None, None, None);
        });
        self.ui(|pc| (pc.set_pieces_from(0), pc.set_stopping(false)));
    }

    /// One up or down the list, for the arrow keys.
    fn step(&self, by: i32) {
        let s = self.now.borrow().clone();
        let at = s.rows.iter().position(|r| r.name == s.chosen).map_or(0, |i| i as i32 + by);
        let Some(row) = s.rows.get(at.max(0) as usize) else { return };
        self.choose(row.name.clone());
        self.ui(|pc| {
            let (from, fit) = (pc.get_from(), pc.get_fit());
            pc.set_from(from.min(at.max(0)).max(at - fit + 1));
        });
    }

    fn act(&self, what: &SharedString) {
        let s = self.now.borrow().clone();
        let folder = match self.page().as_str() {
            "watch" => s.watch.as_ref().and_then(|w| w.open.get(self.long.get())).and_then(|f| f.folder.clone()),
            _ => None,
        };
        if let (Some(f), "folder") = (folder, what.as_str()) {
            thread::spawn(move || act::open_folder(&f));
            return;
        }
        let what = what.to_string();
        self.ask(move |w| w.act(&what));
    }

    fn page(&self) -> String {
        let mut page = String::new();
        self.ui(|pc| page = pc.get_page().into());
        page
    }
}

thread_local! {
    /// The page hasn't been looked at yet, so its thread hasn't started.
    static LATER: RefCell<Option<(Setup, Receiver<Msg>)>> = const { RefCell::new(None) };
}

fn figure(c: &Cell) -> Figure {
    Figure { text: c.text.as_str().into(), faint: c.faint }
}

/// Change only the rows that differ, so what's under the pointer isn't made again.
fn fill<T: Clone + PartialEq + 'static>(now: ModelRc<T>, items: Vec<T>, set: impl FnOnce(ModelRc<T>)) {
    if let Some(list) = now.as_any().downcast_ref::<VecModel<T>>() {
        while list.row_count() > items.len() {
            list.remove(list.row_count() - 1);
        }
        if refresh(&now, &items[..list.row_count()]).is_some() {
            items.into_iter().skip(list.row_count()).for_each(|i| list.push(i));
            return;
        }
        return;
    }
    set(ModelRc::new(VecModel::from(items)));
}

/// Where each label goes, in label heights from the top. They start beside their bands, and move just enough not to overlap.
fn labels(middles: &[f32], room: f32) -> Vec<f32> {
    let mut at: Vec<f32> = middles.iter().map(|m| m * room - 0.5).collect();
    let mut below = room;
    for y in at.iter_mut() {
        *y = y.min(below - 1.0);
        below = *y;
    }
    let mut above = 0.0;
    for y in at.iter_mut().rev() {
        *y = y.max(above);
        above = *y + 1.0;
    }
    at
}

/// "Discord, 426 MB at 04:12", for wherever the pointer is.
fn told(s: &Shown, x: f32, y: f32) -> Option<String> {
    let (band, moment) = pc_paint::at(&s.picture, s.minutes, x, y);
    let (band, moment) = (band?, &s.picture.moments[moment?]);
    let back = ((1.0 - moment.0) * s.minutes).round() as u32;
    let when = match (s.ask.range, back) {
        (_, 0) => "now".into(),
        (Range::Minute, n) => format!("{n} seconds ago"),
        (_, n) => format!("at {}", read::clock((s.end - n) as u64 * 60)),
    };
    Some(format!("{}, {} {when}", s.picture.bands[band].name, s.ask.metric.say(moment.1[band])))
}

/// An app's picture at exactly this many pixels, by averaging, because the window's own drawing doesn't smooth.
fn shrunk(p: &app_icon::Pixels, to: usize) -> Image {
    let px = crate::scene::shrink(&p.rgba, p.size, p.size, 4, to, to);
    let mut out = SharedPixelBuffer::<Rgba8Pixel>::new(to as u32, to as u32);
    out.make_mut_bytes().copy_from_slice(&px);
    Image::from_rgba8_premultiplied(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "try")]
    #[test]
    fn jobs_acceptance_preserves_last_snapshot_and_exact_queue_reason() {
        i_slint_backend_testing::init_no_event_loop();
        let ui = DeskWindow::new().unwrap();
        let pc = ui.global::<Pc>();
        for jobs_status in [JobsStatus::Idle, JobsStatus::Loading, JobsStatus::Unavailable] {
            ThisPc::lay_out_jobs(&pc, &Shown { jobs_status, ..Shown::default() });
            assert!(!pc.get_jobs_known());
            assert!(!pc.get_jobs_empty());
        }
        let jobs = Jobs::read(r#"{
            "version": 1, "at": 1760000000,
            "pc": {"ram_total_gb": 32.0, "ram_free_gb": 12.0,
                   "cores_total": 24, "cores_busy": 23.8, "cpu_pct": 100, "starting_cpu_threads": 1,
                   "gpu_util_pct": 48, "vram_total_gb": 12, "vram_used_gb": 11, "coming_vram_gb": 3,
                   "keep_free_cpu_threads": 2, "keep_free_vram_gb": 1, "slots": {"compile": 0},
                   "model_server": {"processes": 1, "cores": 3.3, "ram_gb": 5.44, "vram_gb": null},
                   "slot_reasons": {"compile": "CPU: queue backpressure"}},
            "line": "1 running · 1 waiting",
            "jobs": [
                {"id": "fake-1", "name": "Texture atlas", "state": "running", "seconds": 23, "ram_gb": 4.1, "asked_gb": 5.2,
                 "cores": 2.5, "vram_gb": 0.5, "asked_vram_gb": 1},
                {"id": "line-2", "name": "Archive export", "state": "waiting", "seconds": 41, "ram_gb": 2, "asked_gb": 8.0,
                 "place": 1, "chat": {"title": "Fixture owner"}, "project": "Sample project",
                 "waiting_for": "RAM: 5.0 GB available; this job requests 8.0 GB"}
            ]
        }"#).unwrap();
        let mut shown = Shown { jobs, jobs_status: JobsStatus::Ready, ..Shown::default() };
        ThisPc::lay_out_jobs(&pc, &shown);
        assert_eq!(pc.get_jobs_memory(), "20.0 / 32.0 GB");
        assert_eq!(pc.get_jobs_cpu(), "100.0% busy · ~23.8 / 24 cores busy");
        assert_eq!(pc.get_jobs_gpu(), "48% busy · 11.0 / 12.0 GB VRAM");
        let guidance = pc.get_jobs_guidance();
        assert_eq!(guidance.row_data(0).unwrap(), "CPU: 1.0 threads over capacity after starts · keeps 2.0 threads free");
        assert_eq!(guidance.row_data(1).unwrap(), "VRAM: 2.0 GB over capacity after bookings · keeps 1.0 GB free");
        assert_eq!(guidance.row_data(2).unwrap(), "Ollama: 1 process · 3.3 cores busy · 5.4 GB RAM");
        assert_eq!(guidance.row_data(3).unwrap(), "Estimated slots: compile 0");
        assert_eq!(guidance.row_data(4).unwrap(), "compile: CPU: queue backpressure");
        assert_eq!(pc.get_jobs_running(), 1);
        assert_eq!(pc.get_jobs_waiting(), 1);
        let running = pc.get_jobs_rows().row_data(0).unwrap();
        assert_eq!(running.cpu, "CPU 2.5 cores busy");
        assert_eq!(running.vram, "VRAM 0.5 GB used · 1.0 GB booked");
        let waiting = pc.get_jobs_rows().row_data(1).unwrap();
        assert_eq!(waiting.ram, "—");
        assert_eq!(waiting.owner, "Fixture owner, Sample project");
        assert_eq!(waiting.position, " · Place 1 in line");
        assert!(waiting.memory.is_empty());
        assert_eq!(waiting.booked, "8.0 GB");
        assert_eq!(waiting.reason, "RAM: 5.0 GB available; this job requests 8.0 GB");
        pc.set_jobs_chosen(waiting.id);
        shown.jobs_status = JobsStatus::Unavailable;
        ThisPc::lay_out_jobs(&pc, &shown);
        assert!(pc.get_jobs_known());
        assert_eq!(pc.get_jobs_chosen(), "line-2");
        assert_eq!(pc.get_jobs_rows().row_count(), 2);
        assert!(pc.get_jobs_note().starts_with("Refresh failed. Last update "));
        assert_eq!(pc.get_jobs_cpu(), "100.0% busy · ~23.8 / 24 cores busy");
        assert_eq!(pc.get_jobs_gpu(), "48% busy · 11.0 / 12.0 GB VRAM");
        assert!(pc.get_jobs_bad());
        assert!(!pc.get_jobs_empty());
        shown.jobs_status = JobsStatus::Ready;
        shown.jobs.at = Some(u64::MAX);
        shown.jobs.jobs[0].paused = Some(true);
        shown.jobs.jobs[0].ram_gb = Some(2.25);
        shown.jobs.jobs[0].commit_gb = Some(6.0);
        ThisPc::lay_out_jobs(&pc, &shown);
        assert_eq!(pc.get_jobs_note(), "Snapshot time unavailable");
        assert_eq!((pc.get_jobs_running(), pc.get_jobs_paused(), pc.get_jobs_waiting()), (0, 1, 1));
        let paused = pc.get_jobs_rows().row_data(0).unwrap();
        assert_eq!(paused.state, "Paused");
        assert_eq!(paused.memory, "2.25 GB resident · 6.00 GB committed");
        shown.jobs.jobs.clear();
        ThisPc::lay_out_jobs(&pc, &shown);
        assert!(pc.get_jobs_known());
        assert_eq!((pc.get_jobs_running(), pc.get_jobs_waiting()), (0, 0));
        assert!(pc.get_jobs_empty());
        assert!(pc.get_jobs_chosen().is_empty());
        shown.jobs = Jobs::read(r#"{"version": 1, "pc": {"gpu_util_pct": null}}"#).unwrap();
        ThisPc::lay_out_jobs(&pc, &shown);
        assert_eq!(pc.get_jobs_cpu(), "—");
        assert_eq!(pc.get_jobs_gpu(), "—");
        assert_eq!(pc.get_jobs_guidance().row_count(), 0);
    }

    #[cfg(feature = "try")]
    #[test]
    fn jobs_acceptance_partial_loads_and_measured_zero() {
        i_slint_backend_testing::init_no_event_loop();
        let ui = DeskWindow::new().unwrap();
        let pc = ui.global::<Pc>();
        let show = |text| {
            let jobs = Jobs::read(text).unwrap();
            ThisPc::lay_out_jobs(&pc, &Shown { jobs, jobs_status: JobsStatus::Ready, ..Shown::default() });
        };

        // A process sample isn't a system CPU reading. A VRAM measurement isn't GPU activity.
        show(r#"{"version":1,"pc":{
            "cores_busy":2.5,"cores_total":8,"cpu_pct":null,"starting_cpu_threads":1,
            "gpu_util_pct":null,"vram_used_gb":3,"vram_total_gb":8,"coming_vram_gb":null,
            "model_server":{"processes":1,"cores":null,"vram_gb":null}
        }}"#);
        assert_eq!(pc.get_jobs_cpu(), "~2.5 / 8 cores busy");
        assert_eq!(pc.get_jobs_gpu(), "3.0 / 8.0 GB VRAM");
        assert_eq!(pc.get_jobs_guidance().row_count(), 1);
        assert_eq!(pc.get_jobs_guidance().row_data(0).unwrap(), "Ollama: 1 process");

        show(r#"{"version":1,"pc":{
            "cpu_pct":25,"cores_busy":null,"cores_total":8,"starting_cpu_threads":1,
            "gpu_util_pct":60,"gpu_temp_c":51,"vram_total_gb":8,"vram_used_gb":null,
            "shared_gpu_gb":4,"coming_vram_gb":0
        }}"#);
        assert_eq!(pc.get_jobs_cpu(), "25.0% busy");
        assert_eq!(pc.get_jobs_gpu(), "60% busy · 51 °C");
        assert_eq!(pc.get_jobs_guidance().row_count(), 1);
        assert_eq!(pc.get_jobs_guidance().row_data(0).unwrap(), "CPU: 5.0 threads free after starts");

        show(r#"{"version":1,"pc":{
            "cpu_pct":0,"cores_busy":0,"cores_total":8,"gpu_util_pct":0,
            "vram_used_gb":0,"vram_total_gb":8,"coming_vram_gb":0,"shared_gpu_gb":4
        }}"#);
        assert_eq!(pc.get_jobs_cpu(), "0.0% busy · ~0.0 / 8 cores busy");
        assert_eq!(pc.get_jobs_gpu(), "0% busy · 0.0 / 8.0 GB VRAM");
        assert_eq!(pc.get_jobs_guidance().row_count(), 1);
        assert_eq!(pc.get_jobs_guidance().row_data(0).unwrap(), "VRAM: 8.0 GB free after bookings");

        show(r#"{"version":1,"pc":{
            "cpu_pct":-1,"cores_busy":-1,"cores_total":8,"starting_cpu_threads":0,
            "gpu_util_pct":101,"vram_used_gb":9,"vram_total_gb":8,"coming_vram_gb":0
        }}"#);
        assert_eq!(pc.get_jobs_cpu(), "—");
        assert_eq!(pc.get_jobs_gpu(), "—");
        assert_eq!(pc.get_jobs_guidance().row_count(), 0);
    }

    #[cfg(feature = "try")]
    #[test]
    fn jobs_acceptance_paused_usage_and_waiting_requests() {
        i_slint_backend_testing::init_no_event_loop();
        let ui = DeskWindow::new().unwrap();
        let pc = ui.global::<Pc>();
        let jobs = Jobs::read(r#"{"version":1,"jobs":[
            {"id":"line-1","state":"waiting","cores":0,"vram_gb":0,"asked_vram_gb":3,"ram_gb":0},
            {"id":"42-100","state":"running","paused":true,"ram_gb":2,"commit_gb":5,
             "cores":null,"vram_gb":1.5,"asked_vram_gb":2,"shared_gpu_gb":4},
            {"id":"43-100","state":"running","cores":0,"vram_gb":0}
        ]}"#).unwrap();
        let mut shown = Shown { jobs, jobs_status: JobsStatus::Ready, ..Shown::default() };
        ThisPc::lay_out_jobs(&pc, &shown);
        assert_eq!((pc.get_jobs_running(), pc.get_jobs_paused(), pc.get_jobs_waiting()), (1, 1, 1));
        let rows = pc.get_jobs_rows();
        let waiting = rows.row_data(0).unwrap();
        assert!(waiting.cpu.is_empty());
        assert_eq!(waiting.ram, "—");
        assert_eq!(waiting.vram, "VRAM 3.0 GB requested");
        let paused = rows.row_data(1).unwrap();
        assert_eq!(paused.state, "Paused");
        assert_eq!(paused.memory, "2.00 GB resident · 5.00 GB committed");
        assert!(paused.cpu.is_empty());
        assert_eq!(paused.vram, "VRAM 1.5 GB used · 2.0 GB booked");
        let idle = rows.row_data(2).unwrap();
        assert_eq!(idle.cpu, "CPU 0.0 cores busy");
        assert_eq!(idle.vram, "VRAM 0.0 GB used");

        pc.set_jobs_chosen(paused.id);
        shown.jobs = Jobs::read(r#"{"version":1,"jobs":[
            {"id":"42-100","state":"running","paused":false,"cores":1.5,
             "vram_gb":null,"asked_vram_gb":2,"shared_gpu_gb":4}
        ]}"#).unwrap();
        ThisPc::lay_out_jobs(&pc, &shown);
        assert_eq!((pc.get_jobs_running(), pc.get_jobs_paused(), pc.get_jobs_waiting()), (1, 0, 0));
        assert_eq!(pc.get_jobs_chosen(), "42-100");
        let resumed = pc.get_jobs_rows().row_data(0).unwrap();
        assert_eq!(resumed.state, "Running");
        assert_eq!(resumed.cpu, "CPU 1.5 cores busy");
        assert_eq!(resumed.vram, "VRAM 2.0 GB booked");
        assert_eq!(resumed.ram, "—");
        assert!(resumed.memory.is_empty());
    }

    #[test]
    fn labels_stay_in_order_and_never_overlap() {
        let at = labels(&[0.95, 0.94, 0.93, 0.5, 0.49], 10.0);
        assert!(at.windows(2).all(|p| p[0] - p[1] >= 0.999), "{at:?}");
        assert!(at[0] <= 9.0 && *at.last().unwrap() >= 0.0, "{at:?}");
        // All of them crowded at the top.
        let at = labels(&[0.05, 0.03, 0.02, 0.01], 10.0);
        assert!(at.windows(2).all(|p| p[0] - p[1] >= 0.999) && *at.last().unwrap() >= 0.0, "{at:?}");
    }
}
