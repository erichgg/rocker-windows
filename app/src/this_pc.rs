//! Joins the This PC page to the numbers. One thread reads the PC once a second while the page is on screen, works out
//! what the page says, and hands it over whole. The window's own thread only lays it out and draws the pictures, so it
//! never waits for Windows. Anything that ends or opens something runs on a thread of its own.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use desk_control::error::{Error, Result};
use desk_control::fake;
use desk_control::pc::act::{self, Again};
use desk_control::pc::apps::{self, Kind};
use desk_control::pc::history::{self, History};
use desk_control::pc::jobs::{Jobs, Load, Reservation, Told, how_long, work_name};
use desk_control::pc::view::{self, Ask, Cell, Detail, Inside, Metric, Picture, Range, Row, Sort, Then};
use desk_control::pc::warn::{self, Verdict};
use desk_control::pc::watch::{self, Findings};
use desk_control::pc::{Key, Process, Reader, Snapshot, read};
use desk_control::place;
use desk_control::takeover::{self, Takeover};
use rocker_theme::{graph, now};
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer, SharedString, Weak};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use crate::pc_paint;
use crate::rows::capital;
use crate::tools::steady::{self, fill};
use crate::{AppRow, BandLabel, DeskWindow, Fact, Figure, JobRow, LaterRow, LongRow, Pc, PieceRow, ThenLine, TileWords, app_icon};

const EVERY: Duration = Duration::from_secs(1);
/// How soon the list moves again once Ctrl is up.
const LET_GO: Duration = Duration::from_millis(100);
/// How long an app gets to close by itself before the page says it's still open.
const PATIENCE: Duration = Duration::from_secs(3);
/// How long a message stays when nothing went wrong.
const SAID_FOR: Duration = Duration::from_secs(6);
/// How often the tool that knows the agents' jobs is asked. It takes a good part of a second of one core each time.
/// Every 5 seconds came to 0.4% of the PC, and the rest of the page takes 0.07% (26 Dec 2026).
const ASK_JOBS: Duration = Duration::from_secs(20);

// Public builds accept data only. No command or private queue installation is needed.
#[cfg(not(feature = "jobs"))]
pub fn jobs_file(home: &std::path::Path) -> Option<PathBuf> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    if home.as_os_str().is_empty() { return None; }
    let path = home.join("jobs.json");
    let info = path.symlink_metadata().ok()?;
    (info.is_file() && info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0).then_some(path)
}

#[cfg(not(feature = "jobs"))]
fn queue_report(home: &std::path::Path) -> Option<String> {
    use std::io::Read;
    const LIMIT: u64 = 8 * 1024 * 1024;
    let mut text = String::new();
    std::fs::File::open(jobs_file(home)?).ok()?.take(LIMIT + 1).read_to_string(&mut text).ok()?;
    (text.len() <= LIMIT as usize).then_some(text)
}

// ---- what the two threads say to each other ----

#[derive(Clone, Copy, PartialEq, Eq)]
enum View { Hidden, Quick, Page }

enum Reading {
    Quick(Tiles),
    Page(Box<Shown>),
}

enum Msg {
    View(View),
    /// Change what's asked for, and answer at once with the numbers there are.
    Ask(Box<dyn FnOnce(&mut Work) + Send>),
    Did(Did),
    JobStopped(String),
    Stop,
}

/// How something he asked for went.
enum Did {
    /// `id` is the app's.
    Ended { text: String, id: String, again: Option<Again> },
    /// It was asked to close, and it's still there.
    Asks(Asked),
    /// It didn't work, which is said beside what he pressed.
    Stuck(Trouble),
    Said { text: String, bad: bool },
    /// It closed, and it wouldn't open again. That stays until he has seen it, because the app is gone from the list.
    NotOpened { text: String, id: String, again: Option<Again> },
    Opened(Again),
    /// What he typed in Run, and why it didn't open.
    Ran(Option<String>),
}

/// An app that was asked to close and hasn't yet, with what opens that same app again.
#[derive(Clone)]
struct Asked {
    app: String,
    keys: Vec<Key>,
    again: Option<Again>,
}

/// One message at the bottom of the page. Each has its own number, because two can say the same thing.
struct Note {
    id: u64,
    text: String,
    about: About,
    /// What "Open it again" opens, when it has that button.
    again: Option<Again>,
    /// When it was first on the page.
    at: Option<Instant>,
}

/// What settles a failure.
#[derive(PartialEq)]
enum About {
    /// Only closing the message.
    Nothing,
    /// The next reading that works.
    Reading,
    /// The next thing he runs.
    Run,
    /// Another try at the app with this id.
    App(String),
}

impl Note {
    fn way(&self) -> &'static str {
        if self.again.is_some() { "again" } else { "" }
    }
}

/// Something on the right that he tried to close or end, and that's still there.
#[derive(Clone, Default)]
struct Trouble {
    /// Its number, when it's said at the bottom of the page.
    note: u64,
    /// The app's id.
    id: String,
    /// The app, or what's inside it.
    title: String,
    /// Every process it set out to end.
    keys: Vec<Key>,
    big: String,
    say: String,
    bad: bool,
    /// The ones only an administrator can end.
    admin: Vec<Key>,
    /// The ones that wouldn't end for another reason, and why.
    failed: Vec<(Key, String)>,
    /// What happened to it once it's all gone: "ended" or "stopped".
    done: &'static str,
}

impl Trouble {
    fn new(d: &Detail, big: String, say: &str) -> Trouble {
        Trouble { id: d.id.clone(), title: d.title.clone(), keys: d.keys.clone(), big, say: say.into(), bad: true, done: "ended", ..Trouble::default() }
    }

    /// In one line, for when it isn't beside what it's about.
    fn line(&self) -> String {
        format!("{}. {}", self.big, self.say)
    }
}

/// What a button was for when he pressed it. The newest thing by the time it's handled can be about another app.
#[derive(Default)]
struct Press {
    /// What was on the right, with its exact processes.
    meant: Option<Detail>,
    /// The ones on the right that only an administrator can end.
    admin: Vec<Key>,
    /// The ones with a window to show.
    asks: Vec<Key>,
    /// The number of the message at the bottom.
    said: u64,
}

impl Shown {
    /// An app in the selected history sample may already have closed.
    fn missing_icons(&self, tried: &HashSet<String>) -> Vec<String> {
        self.rows.iter().filter_map(|r| r.program.as_ref())
            .chain(self.then_programs.iter().flatten())
            .filter(|p| !tried.contains(*p)).cloned().collect()
    }

    /// The app that was chosen has left the list, so this shows another one.
    fn lost(&self, was: &Shown) -> bool {
        !was.chosen_id.is_empty() && self.chosen_id != was.chosen_id && !self.rows.iter().any(|r| r.id == was.chosen_id)
    }

    fn press(&self, meant: Option<Detail>) -> Press {
        Press { meant, admin: self.admin_keys.clone(), asks: self.asks.clone(), said: self.said_id }
    }
}

/// Everything the page shows, ready to lay out.
#[derive(Default, Clone)]
struct Shown {
    sentence: String,
    bad: bool,
    full: bool,
    network: String,
    tabs: [String; 4],
    count: String,
    processes: String,
    held: bool,
    /// What was open at the moment he clicked, and each one's program if it's been seen.
    then: Option<Then>,
    then_programs: Vec<Option<String>>,
    then_says: String,
    /// What each of them has now.
    then_now: Vec<Cell>,
    rows: Vec<Row>,
    /// The name of the app on the right, and its id.
    chosen: String,
    chosen_id: String,
    /// Every app's name and id, in the list or not.
    ids: Vec<(String, String)>,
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
    /// The windows "Show window" is for, when it's there.
    asks: Vec<Key>,
    /// The bold line on the right and the one under it, whether that's bad news, and whether an administrator could end it.
    big: String,
    say: String,
    say_bad: bool,
    admin: bool,
    /// The ones that button is for.
    admin_keys: Vec<Key>,
    /// The message at the bottom: what it says, whether that's bad news, which button it has, and its number.
    said: Option<(String, bool, &'static str)>,
    said_id: u64,
    watch: Option<Findings>,
    jobs: Jobs,
    jobs_status: JobsStatus,
    jobs_feedback: String,
    stopping_job: bool,
    later: Later,
}

/// The three tiles on Quick, whatever Running now is showing.
#[derive(Clone, Default, PartialEq)]
struct Tiles {
    /// Memory, the processor, and the graphics card: its number, and what's under it. Empty until it's known.
    says: [(String, String); 3],

}

/// What T3 Code will start by itself, as Rocker reads it. A newer queue sends this list, and then it isn't read here.
#[derive(Clone, Default)]
struct Later {
    /// When, in seconds since 1970, what, and from whom.
    starts: Vec<(u64, String, String)>,
    known: bool,
    failed: bool,
}

#[derive(Clone, Copy, Default)]
enum JobsStatus {
    #[default]
    Idle,
    Loading { was_ready: bool },
    Ready,
    Unavailable,
    Incompatible,
}

impl JobsStatus {
    fn for_display(self, age: Option<u64>) -> Self {
        // A routine refresh shouldn't replace the counts with a warning.
        // A retry after a failure must keep the warning until it succeeds.
        match self {
            Self::Loading { was_ready: true } if age.is_some_and(|s| s < 30) => Self::Ready,
            status => status,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum JobsView {
    Jobs,
    Performance,
    Hidden,
}

fn jobs_sentence(running: i32, paused: i32, waiting: i32, reason: Option<&str>) -> String {
    let mut parts = Vec::new();
    for (n, state) in [(running, "running"), (paused, "paused"), (waiting, "waiting")] {
        if n > 0 {
            let noun = if parts.is_empty() { " job" } else { "" };
            let plural = if n > 1 && !noun.is_empty() { "s" } else { "" };
            let verb = if n == 1 { "is" } else { "are" };
            parts.push(format!("{n}{noun}{plural} {verb} {state}"));
        }
    }
    if let Some(why) = reason && waiting > 0 {
        parts.last_mut().unwrap().push_str(&format!(" for {why}"));
    }
    match parts.pop() {
        None => "No jobs are running or waiting.".into(),
        Some(last) if parts.is_empty() => format!("{last}."),
        Some(last) => format!("{}{} and {last}.", parts.join(", "), if parts.len() > 1 { "," } else { "" }),
    }
}

/// How much of the memory should be in use while there's work: the queue's own aim.
const AIM: (f64, f64) = (85.0, 90.0);

/// The first job in line.
#[derive(Clone, Copy)]
struct Next<'a> {
    name: &'a str,
    why: Option<&'a str>,
    /// The memory it needs, and what's free for it, in GB.
    short: Option<(f64, f64)>,
}

/// When somebody has the whole PC, how much of it is free says nothing to anybody else. This is what the headline says then.
fn whole_pc_taken(jobs: &Jobs, now: u64) -> Option<&Reservation> {
    jobs.reservations.rows().iter().find(|r| {
        r.whole_pc == Some(true) && r.state.as_deref() == Some("in_use")
            && r.starts().is_none_or(|start| start <= now) && r.ends().is_none_or(|end| end > now)
    })
}

fn reservation_owner(r: &Reservation) -> &str {
    r.title.as_deref().map(str::trim).filter(|name| !name.is_empty() && *name != "unknown")
        .or_else(|| r.chat_title()).or_else(|| r.lead_title()).or_else(|| r.project()).unwrap_or_default()
}

fn whole_pc_text(r: &Reservation, next: Option<&str>) -> String {
    let until = r.ends().map_or_else(String::new, |end| format!(" until {}", read::job_time(end)));
    format!("The whole PC is reserved{until}.{}", next.map_or_else(String::new, |name| format!(" {name} is first in line.")))
}

/// Whether the PC is full, and otherwise what the first job in line needs. Empty when the queue hasn't said how full it is.
fn how_full(load: &Load, waiting: i32, next: Option<Next>) -> String {
    let Some(memory) = load.memory().map(|(used, total)| used / total * 100.0) else { return String::new() };
    if memory >= AIM.0 {
        return format!("The PC is full, with {memory:.0}% of its memory in use.");
    }
    if let Some(cpu) = load.cpu_utilization().filter(|n| *n >= AIM.1) {
        return format!("The PC is full, with its processor {cpu:.0}% busy.");
    }
    match next {
        // Room is rounded down, so it never looks like enough.
        Some(Next { name, why, short: Some((need, room)) }) => {
            let of = if why == Some("graphics memory") { " of graphics memory" } else { "" };
            format!("The PC isn't full. {name} is first in line, but it needs {need:.1} GB{of} and {:.1} GB is free for jobs.", (room * 10.0).floor() / 10.0)
        }
        Some(Next { name, why: Some(why), .. }) => format!("The PC isn't full. {name} is first in line, and it's waiting for {why}."),
        Some(Next { name, .. }) => format!("The PC isn't full. {name} is first in line."),
        None if waiting > 0 => "The PC isn't full.".into(),
        None => "The PC has room, and nothing is waiting.".into(),
    }
}

/// The queue's own words, for the details. It calls a reservation quiet time, and on a screen that reads as time to stay
/// off the PC. The reservation is for using the PC (28 December 2026).
fn queue_words(raw: &str) -> String {
    raw.replace("quiet time", "a reservation").replace("quiet:", "reserved:")
}

#[derive(Default)]
struct QuietTime {
    until: Option<String>,
    next: Option<String>,
    note: String,
    details: Vec<SharedString>,
}

impl QuietTime {
    fn wait_reason(&self, job: &desk_control::pc::jobs::Job) -> String {
        // A reservation doesn't hold every kind of work. Trust the gate's
        // decision for this ticket, even when the whole PC has a booking.
        if job.wait_reason().is_some_and(|why| why.starts_with("quiet:") || why.starts_with("reserved:")) {
            if let Some(until) = &self.until {
                return format!("The PC is reserved until {until}.");
            }
            if let Some(start) = &self.next {
                if job.usual().is_none() {
                    return format!("The queue doesn't know how long this job will take, and the PC is reserved from {start}.");
                }
                return format!("It might not finish before the PC is reserved at {start}.");
            }
        }
        job.plain_wait()
    }
}

/// When the last one ended, and the queue's own words for how.
fn last_reservation(jobs: &Jobs) -> Option<(String, String)> {
    let last = jobs.last_reservation.as_ref()?;
    Some((last.ended().map_or_else(String::new, |at| format!("{}, ", read::job_time(at))), last.text()?.to_owned()))
}

/// Rows that make no sense are counted, so a short list never looks like the whole one.
fn cant_be_read(n: usize) -> LaterRow {
    let what = format!("{n} more can't be read");
    LaterRow { what: what.as_str().into(), title: what.as_str().into(), tip: what.into(), coming: true, ..Default::default() }
}

fn quiet_time(jobs: &Jobs, now: f64) -> QuietTime {
    let mut periods: Vec<_> = jobs.quiet.iter().flatten().filter_map(|q| {
        let (start, end) = q.upcoming(now)?;
        Some((start, end, q))
    }).collect();
    periods.sort_by(|a, b| a.0.total_cmp(&b.0));
    // One without its times could be going on now.
    let damaged = jobs.quiet.iter().flatten().any(|q| q.times().is_none());
    let mut quiet = QuietTime::default();
    for (start, end, booking) in periods {
        let reason = booking.purpose();
        let owner = booking.booked_by();
        let (from, until) = (read::job_time(start as u64), read::job_time(end as u64));
        let why = reason.map(|why| why.trim_end_matches('.'));
        // What it's for says more than who asked, so that goes first.
        let what = why.or(owner).map(|name| format!(" for {name}")).unwrap_or_default();
        let who = owner.filter(|_| why.is_some()).map(|name| format!(" Booked by {name}.")).unwrap_or_default();
        if quiet.details.is_empty() {
            if start <= now {
                quiet.until = Some(until.clone());
                quiet.note = format!("Reserved{what} until {until}.{who}");
            } else {
                quiet.next = Some(from.clone());
                quiet.note = format!("Open to everyone until {from}.");
            }
        }
        quiet.details.push(format!("Reserved{what} from {from} to {until}.{who}").into());
        if let Some(lead) = booking.lead_title() {
            quiet.details.push(format!("Lead, {lead}").into());
        }
        if let Some(project) = booking.project.as_deref().filter(|p| !p.trim().is_empty() && *p != "unknown") {
            quiet.details.push(format!("Project, {project}").into());
        }
    }
    // A queue that doesn't say isn't the same as one with nothing reserved.
    if quiet.details.is_empty() && jobs.quiet.is_some() {
        quiet.note = "Open to everyone.".into();
    }
    if damaged && quiet.until.is_none() {
        quiet.note = "A reservation can't be read right now.".into();
    }
    quiet
}

fn known(n: Option<f64>) -> Option<f64> {
    n.filter(|n| n.is_finite() && *n >= 0.0)
}

fn gb(n: Option<f64>) -> String {
    known(n).map_or_else(|| "–".into(), |n| {
        if n > 0.0 && n < 0.1 { format!("{:.0} MB", (n * 1024.0).ceil()) } else { format!("{n:.1} GB") }
    })
}

/// "7 GB, 4 cores, 8 GB graphics", or in full. Nothing at all isn't worth a word.
fn amounts(cores: Option<f64>, ram: Option<f64>, vram: Option<f64>, full: bool) -> String {
    let some = |n: Option<f64>| known(n).filter(|n| *n > 0.0);
    let short = |n| gb(Some(n)).replace(".0 GB", " GB");
    let count = |n: f64| format!("{n:.1}").trim_end_matches(".0").to_owned();
    [
        some(ram).map(|n| if full { format!("{} of memory", short(n)) } else { short(n) }),
        some(cores).filter(|n| *n >= 0.05).map(|n| format!("{} {}", count(n), if count(n) == "1" { "core" } else { "cores" })),
        some(vram).map(|n| if full { format!("{} of graphics memory", short(n)) } else { format!("{} graphics", short(n)) }),
    ].into_iter().flatten().collect::<Vec<_>>().join(", ")
}

/// Whether somebody has it now, when they get it, or that it holds nobody up. The sentence has the time too, but a long name
/// can push that off the end.
fn reserved_when(r: &Reservation, now: u64, fresh: bool) -> String {
    let until = r.ends().map(|end| if end.saturating_sub(now) < 12 * 3600 { read::clock(end) } else { read::job_time(end) });
    if r.ends().is_some_and(|end| end <= now) && (!fresh || r.state.as_deref() == Some("in_use")) {
        return "Should be over".into();
    }
    match (r.state.as_deref(), until) {
        (Some("in_use"), Some(until)) if fresh => format!("Now, until {until}"),
        (Some("in_use"), None) if fresh => "Now".into(),
        (Some("waiting"), _) => "Not running, holds nobody".into(),
        (_, until) => match (r.starts().filter(|start| *start > now), until) {
            (Some(start), Some(until)) => format!("{} to {until}", read::coming(start, now)),
            (Some(start), None) => read::coming(start, now),
            (None, Some(until)) => format!("Until {until}"),
            (None, None) => "Not given".into(),
        },
    }
}

/// The queue's own sentence first, and then who asked and why.
fn reservation_lines(r: &Reservation, several: bool) -> Vec<String> {
    use desk_control::pc::jobs::Sentence;
    let mut lines = vec![r.text().unwrap_or_default().to_owned()];
    let named = [("Why", r.purpose()), ("From", r.chat_title()), ("Lead", r.lead_title()), ("Project", r.project()),
        ("On", r.machine.as_deref().filter(|_| several))];
    lines.extend(named.into_iter().filter_map(|(name, value)| Some(format!("{name}, {}", value?))));
    lines
}

#[derive(Default)]
struct Capacity {
    cpu: String,
    graphics: String,
    ram: String,
}

fn queue_capacity(load: &Load) -> Capacity {
    let mut result = Capacity::default();
    let capacity = [
        (&mut result.cpu, "cores", "after jobs start", load.cpu_after_starts(), load.keep_free_cpu_threads),
        (&mut result.graphics, "GB", "after what's set aside", load.vram_after_bookings(), load.keep_free_vram_gb),
    ];
    for (out, unit, when, available, reserve) in capacity {
        let free = available.map(|n| {
            let amount = n.abs();
            let digits = if (amount * 10.0 - (amount * 10.0).round()).abs() > 0.00001 { 2 } else { 1 };
            let state = if n < 0.0 { "short" } else { "free" };
            let unit = if amount == 1.0 && unit == "cores" { "core" } else { unit };
            format!("{amount:.digits$} {unit} {state} {when}")
        });
        let reserve = known(reserve).map(|n| format!("{n:.1} {unit} kept free"));
        *out = [free, reserve].into_iter().flatten().collect::<Vec<_>>().join(", ");
    }
    let coming = known(load.coming_ram_gb).map(|n| format!("{n:.1} GB for jobs starting now"));
    let reserve = known(load.keep_free_ram_gb).map(|n| format!("{n:.1} GB kept free"));
    result.ram = [coming, reserve].into_iter().flatten().collect::<Vec<_>>().join(", ");
    result
}

fn queue_guidance(load: &Load, capacity: &Capacity) -> Vec<SharedString> {
    let mut lines = Vec::new();
    if let Some(profile) = load.profile.as_deref().filter(|s| !s.trim().is_empty()) {
        lines.push(format!("Queue settings, {profile}").into());
    }
    for (name, detail) in [("Processor", &capacity.cpu), ("Graphics memory", &capacity.graphics), ("Memory", &capacity.ram)] {
        if !detail.is_empty() {
            lines.push(format!("{name}, {detail}").into());
        }
    }
    if let Some(server) = &load.model_server {
        let usage = [
            server.processes.map(|n| if n == 1 { "1 process".into() } else { format!("{n} processes") }),
            known(server.cores).map(|n| format!("{n:.1} cores busy")),
            known(server.ram_gb).map(|n| format!("{n:.1} GB RAM")),
            known(server.vram_gb).map(|n| format!("{n:.1} GB graphics memory")),
        ].into_iter().flatten().collect::<Vec<_>>().join(", ");
        if !usage.is_empty() {
            lines.push(format!("Ollama, {usage}").into());
        }
    }
    if let Some(slots) = load.slots.as_ref().filter(|slots| !slots.is_empty()) {
        // Aliases describe the same capacity. They must never be added.
        let mut estimates = std::collections::BTreeMap::new();
        for (class, count) in slots {
            let (low, high) = estimates.entry(work_name(class)).or_insert((*count, *count));
            *low = (*low).min(*count);
            *high = (*high).max(*count);
        }
        let text = estimates.into_iter().map(|(name, (low, high))| {
            if low == high { format!("{name} {low}") } else { format!("{name} {low} to {high}") }
        }).collect::<Vec<_>>().join(", ");
        lines.push(format!("Estimated starts by type\n{text}").into());
    }
    if let Some(reasons) = &load.slot_reasons {
        let mut groups = std::collections::BTreeMap::<_, Vec<_>>::new();
        for (class, reason) in reasons.iter().filter(|(_, why)| !why.trim().is_empty()) {
            let names = groups.entry(reason.trim()).or_default();
            let name = work_name(class);
            if !names.contains(&name) { names.push(name); }
        }
        lines.extend(groups.into_iter().map(|(reason, names)| SharedString::from(format!("{}, {}", names.join(", "), queue_words(reason)))));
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
    rates_ready: bool,
    history: History,
    /// The last two minutes, second by second. Only as old as the window.
    seconds: History,
    verdict: Verdict,
    judged: Option<Instant>,
    /// He picked how far back it goes, so it stays there.
    ranged: bool,
    /// He's holding Ctrl, so the list stands still.
    held: bool,
    /// He's held it long enough to be told. Ctrl+F and the like are over sooner.
    says_held: bool,
    /// The moment he clicked on the picture, as the history counts it: seconds for a minute, and otherwise minutes.
    moment: Option<u32>,
    /// Where each app's program was the last time it was open, for its picture in an older moment.
    programs: HashMap<String, String>,
    colours: HashMap<String, usize>,
    asks: Vec<Asked>,
    /// The newest message that nothing went wrong.
    said: Option<Note>,
    /// What failed, until he closes the message or it's settled. The newest is last.
    failures: Vec<Note>,
    /// The same for what's still running, which is said beside the app while he's on it.
    troubles: Vec<Trouble>,
    /// The number of the newest message.
    posted: u64,
    detail: Option<Detail>,
    watch_file: Option<PathBuf>,
    watch: Option<Findings>,
    jobs_command: Vec<String>,
    jobs: Jobs,
    jobs_answer: Option<read::Answer>,
    jobs_asked: Option<Instant>,
    jobs_view: JobsView,
    jobs_status: JobsStatus,
    jobs_feedback: String,
    pending_stop_result: Option<String>,
    stopping_job: bool,
    later: Later,
    later_asked: Option<Instant>,
    view: View,
    home: PathBuf,
    tell: Sender<Msg>,
}

include!(concat!(env!("OUT_DIR"), "/graph-palette.rs"));

impl Work {
    fn new(setup: Setup) -> Work {
        Work {
            ask: Ask::default(),
            reader: Reader::new(false),
            rates_ready: false,
            now: None,
            history: History::default(),
            seconds: History::default(),
            verdict: Verdict::Fine { app: "Windows".into(), memory: 0, most: true },
            judged: None,
            ranged: false,
            held: false,
            says_held: false,
            moment: None,
            programs: HashMap::new(),
            colours: HashMap::new(),
            asks: Vec::new(),
            said: None,
            failures: Vec::new(),
            troubles: Vec::new(),
            posted: 0,
            detail: None,
            watch_file: setup.watch_file,
            watch: None,
            jobs_command: setup.jobs_command,
            jobs: Jobs::default(),
            jobs_answer: None,
            jobs_asked: None,
            jobs_view: JobsView::Performance,
            jobs_status: JobsStatus::Idle,
            jobs_feedback: String::new(),
            pending_stop_result: None,
            stopping_job: false,
            later: Later::default(),
            later_asked: None,
            view: View::Page,
            home: setup.home,
            tell: setup.tell,
        }
    }

    /// Performance shares this reading for search and the selected agent.
    fn jobs_needed(&self) -> bool {
        if self.view != View::Page { return false; }
        match self.jobs_view {
            JobsView::Jobs => true,
            JobsView::Performance => !self.ask.find.is_empty() || self.ask.job.is_some()
                || self.detail.as_ref().is_some_and(|d| d.kind == Kind::Agents),
            JobsView::Hidden => false,
        }
    }

    fn stop_selected_job(&mut self, selected: &str) {
        if self.stopping_job || self.jobs_view != JobsView::Jobs {
            return;
        }
        // The confirmation carries the exact creation time. Don't resolve a
        // name or row index against a newer reading.
        let root = self.jobs.jobs.iter().find(|job| job.selection() == selected)
            .and_then(|job| job.verified_root())
            .filter(|_| matches!(self.jobs_status, JobsStatus::Ready | JobsStatus::Loading { .. }));
        let Some(root) = root else {
            self.jobs_feedback = "Rocker can't verify which job to stop.".into();
            return;
        };
        let tell = self.tell.clone();
        self.stopping_job = true;
        self.jobs_feedback = "Stopping the job…".into();
        thread::spawn(move || {
            let text = match act::stop_job(root) {
                Ok(None) => "That job had already finished.",
                Ok(Some(done)) if !done.admin.is_empty() => "Part of that job needs an administrator to stop it.",
                Ok(Some(done)) if done.failed.is_empty() => "The job stopped.",
                _ => "Rocker couldn't stop that job.",
            };
            let _ = tell.send(Msg::JobStopped(text.into()));
        });
    }

    fn job_stopped(&mut self, note: String, seen: bool) {
        self.stopping_job = false;
        self.jobs_feedback.clear();
        self.pending_stop_result = Some(note);
        if seen && self.jobs_view == JobsView::Jobs {
            self.cancel_jobs();
            self.request_jobs();
        }
    }

    fn ask_jobs(&mut self) {
        if !self.jobs_needed() {
            self.cancel_jobs();
            return;
        }
        if let Some(answer) = &self.jobs_answer {
            let text = match answer.output.try_recv() {
                Err(TryRecvError::Empty) => return,
                said => said.ok(),
            };
            self.jobs_answer = None;
            self.receive_jobs(text.as_deref());
        }
        if self.jobs_asked.is_none_or(|t| t.elapsed() >= ASK_JOBS) {
            self.request_jobs();
        }
    }

    fn receive_jobs(&mut self, text: Option<&str>) {
        // A file can outlive its producer. Only the older command protocol permits an undated reply.
        let received = text.and_then(Jobs::read).filter(|j| cfg!(feature = "jobs") || j.at.is_some());
        let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_secs();
        if let Some(jobs) = received.filter(|next| self.jobs.accepts(next, now, ASK_JOBS.as_secs())) {
            self.jobs = jobs;
            self.jobs_status = JobsStatus::Ready;
            self.reader.label(self.jobs.labels());
        } else {
            self.jobs_status = if text.is_some_and(Jobs::unsupported_version) {
                JobsStatus::Incompatible
            } else {
                JobsStatus::Unavailable
            };
            self.reader.label(Vec::new());
        }
    }

    /// T3 Code's schedule, as often as the queue. A busy disk keeps the last answer, and the page says so when there's none.
    #[cfg(feature = "jobs")]
    fn ask_later(&mut self) {
        use desk_control::t3_later;
        if self.jobs.starts.sent() {
            // The queue reads the same list. If it stops sending it, this one is read again at once.
            self.later_asked = None;
            return;
        }
        if self.jobs_view != JobsView::Jobs || self.later_asked.is_some_and(|t| t.elapsed() < ASK_JOBS) {
            return;
        }
        self.later_asked = Some(Instant::now());
        let home = fake::folder().or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from)).unwrap_or_default();
        match t3_later::read(&home.join(".t3/userdata")) {
            None => self.later = Later { known: true, ..Later::default() },
            Some(Ok(starts)) => self.later = Later { starts: starts.into_iter().map(|s| (s.at, s.what, s.from)).collect(), known: true, failed: false },
            Some(Err(e)) if self.later.known && !self.later.failed && t3_later::slow(&e) => {}
            Some(Err(_)) => self.later = Later { known: true, failed: true, ..Later::default() },
        }
    }

    fn cancel_jobs(&mut self) {
        if self.jobs_answer.take().is_some() {
            self.jobs_status = match self.jobs_status {
                JobsStatus::Loading { was_ready: true } => JobsStatus::Ready,
                _ if self.jobs.has_snapshot() => JobsStatus::Unavailable,
                _ => JobsStatus::Idle,
            };
        }
    }

    fn request_jobs(&mut self) {
        if self.view != View::Page { return; }
        if self.jobs_view == JobsView::Jobs && !self.stopping_job
            && (self.pending_stop_result.is_some() || self.jobs_answer.is_none()) {
            self.jobs_feedback = self.pending_stop_result.take().unwrap_or_default();
        }
        #[cfg(not(feature = "jobs"))]
        if self.jobs_view == JobsView::Jobs {
            self.jobs_asked = Some(Instant::now());
            self.receive_jobs(queue_report(&self.home).as_deref());
        }
        #[cfg(feature = "jobs")]
        if self.jobs_answer.is_none() && let [program, words @ ..] = &self.jobs_command[..] {
            self.jobs_asked = Some(Instant::now());
            self.jobs_answer = read::answer(program, &words.iter().map(String::as_str).collect::<Vec<_>>());
            if self.jobs_answer.is_none() {
                self.reader.label(Vec::new());
            }
            self.jobs_status = if self.jobs_answer.is_some() {
                JobsStatus::Loading { was_ready: matches!(self.jobs_status, JobsStatus::Ready) }
            } else {
                JobsStatus::Unavailable
            };
        }
    }

    fn look(&mut self) {
        self.ask_jobs();
        #[cfg(feature = "jobs")]
        if self.view == View::Page { self.ask_later(); }
        #[cfg(not(feature = "released"))]
        if fake::on() && self.home.join("fail-processes").exists() {
            self.failed(About::Reading, "Windows didn't answer: stand-in unavailable".into(), None);
            return;
        }
        match self.reader.read() {
            Ok(mut now) => {
                for (app, mb) in fake::staged() {
                    pretend(&mut now, &app, mb << 20);
                }
                // Keep the program for a later look back, even on Quick. Read its icon
                // only if it actually appears in the current or historical list.
                for a in &now.apps {
                    if let Some(p) = a.program.as_ref().filter(|p| self.programs.get(&a.name) != Some(p)) {
                        self.programs.insert(a.name.clone(), p.clone());
                    }
                }
                // The first reading is a baseline. Never draw or save it as
                // a second of zero processor, file and network activity.
                self.rates_ready = self.now.is_some();
                if self.rates_ready {
                    self.history.push(history::now(), &now);
                }
                // Linux's memory used to be counted under a row of its own, which any virtual machine shared.
                let linux = |a: &desk_control::pc::App| a.name == apps::LINUX && a.parts.iter().flat_map(|p| &p.processes).any(|p| p.file.eq_ignore_ascii_case(apps::LINUX_MEMORY));
                if now.apps.iter().any(linux) {
                    self.history.join("Virtual PCs", apps::LINUX);
                }
                let second = history::seconds();
                if self.rates_ready { self.seconds.push(second, &now); }
                self.seconds.moments.retain(|m| m.minute + 65 >= second);
                // It goes through the whole day for every app, and its answer changes slowly.
                if self.judged.is_none_or(|at| at.elapsed() > Duration::from_secs(10)) {
                    self.verdict = warn::verdict(&now, &self.history);
                    self.judged = Some(Instant::now());
                    // It has been growing for hours, and an hour of it looks flat.
                    if matches!(self.verdict, Verdict::Leak { .. }) && !self.ranged {
                        self.ask.range = Range::Day;
                    }
                } else if let Verdict::Fine { .. } = &self.verdict
                    && let Some(fine) = warn::fine(&now)
                {
                    self.verdict = fine;
                }
                self.now = Some(now);
                self.failures.retain(|n| n.about != About::Reading);
            }
            Err(e) => self.failed(About::Reading, format!("Windows didn't answer: {e}"), None),
        }
        let here = |keys: &[Key]| self.now.as_ref().is_some_and(|n| n.apps.iter().any(|a| a.keys().iter().any(|k| keys.contains(k))));
        self.troubles.retain(|t| here(&t.keys));
        // Those that were asked to close, and have done it since.
        let (open, closed): (Vec<Asked>, Vec<Asked>) = std::mem::take(&mut self.asks).into_iter().partition(|a| here(&a.keys));
        self.asks = open;
        for a in closed {
            self.good(format!("{} closed", a.app), a.again);
        }
    }

    /// A minute counts in seconds, so its moments mean nothing to the others.
    fn go_back(&mut self, range: Range) {
        if (range == Range::Minute) != (self.ask.range == Range::Minute) {
            self.moment = None;
        }
        self.ask.range = range;
    }

    /// Both views share the sample and its history. Only Running needs the table and graph.
    fn reading(&mut self) -> Option<Reading> {
        match self.view {
            View::Hidden => None,
            View::Quick => self.now.as_ref().map(|now| Reading::Quick(self.tiles(now))),
            View::Page => self.shown().map(|s| Reading::Page(Box::new(s))),
        }
    }

    fn tiles(&self, now: &Snapshot) -> Tiles {
        let t = &now.totals;
        let gb = |b: u64| b as f64 / (1u64 << 30) as f64;
        let memory = (format!("{:.1} GB", gb(t.memory_used)), format!("of {:.0} GB", gb(t.memory)));
        let processor = if self.rates_ready {
            let most = now.apps.iter().filter(|a| Metric::Processor.can_be_the_most(a.kind)).max_by(|a, b| a.using.processor.total_cmp(&b.using.processor));
            let most = most.filter(|a| a.using.processor >= 1.0).map(|a| format!("{}, {:.0}%", a.name, a.using.processor));
            (format!("{:.0}%", t.processor), most.unwrap_or_else(|| "Nothing heavy".into()))
        } else {
            Default::default()
        };
        // Windows says how busy the whole card is, and how much of its memory each app has, but not which app keeps it busy.
        let card = t.card.as_ref().map(|c| (format!("{}%", c.busy), if c.busy < 10 { "Nothing heavy".into() } else { format!("{:.1} of {:.0} GB", gb(c.used), gb(c.memory)) }));
        Tiles {
            says: [memory, processor, card.unwrap_or_else(|| (String::new(), "Can’t be read".into()))],
        }
    }

    fn band_colours(&mut self, picture: &Picture) -> Vec<usize> {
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
        colours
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
        self.fade(Instant::now());
        if self.now.is_none() {
            let error = self.failures.iter().find(|n| n.about == About::Reading)?;
            return Some(Shown { sentence: error.text.clone(), bad: true, ask: self.ask.clone(), ..Default::default() });
        }
        if !self.rates_ready && (self.ask.metric != Metric::Memory || !matches!(self.ask.sort, Sort::Name | Sort::Memory)) {
            return None;
        }
        let now = self.now.take()?;
        let (history, end) = match self.ask.range {
            Range::Minute => (&self.seconds, history::seconds()),
            _ => (&self.history, history::now()),
        };
        let mut rows = view::rows(&now, history, end, &self.ask, &self.verdict, &self.jobs);
        let mut tabs = view::tabs(&now);
        let hide = |cells: &mut [Cell; 4]| {
            if !self.rates_ready {
                cells[1] = Cell::default();
                cells[3] = Cell::default();
            }
            if now.totals.card.is_none() { cells[2] = Cell::default(); }
        };
        if !self.rates_ready {
            tabs[1].clear();
            tabs[3].clear();
        }
        for row in &mut rows { hide(&mut row.cells); }
        let then = self.moment.and_then(|at| view::then(history, end, self.ask.range, self.ask.metric, at));
        self.moment = then.as_ref().map(|t| t.at);
        let then_programs = then.iter().flat_map(|t| &t.rows).map(|r| self.programs.get(&r.name).cloned()).collect();
        // The one that's chosen may be out of the list while he's looking for another.
        let mut ask = self.ask.clone();
        ask.app = ask.app.filter(|a| rows.iter().any(|r| r.id == *a));
        // What's wrong, or the biggest he can do something about. On a full PC it's the app the sentence starts with.
        let first = rows.iter().find(|r| if self.verdict.is_full() { r.name == self.verdict.app() } else { r.growing }).or_else(|| rows.iter().find(|r| !matches!(r.kind, Kind::Shared | Kind::Windows))).or(rows.first());
        let mut detail = view::detail(&now, history, end, &ask, first.map(|r| r.id.as_str()), &self.verdict, &self.jobs);
        if let Some(d) = &mut detail {
            view::settle(d, &self.history, history::now(), &self.seconds, &self.verdict);
            if !self.rates_ready { d.busy = None; }
            for part in &mut d.pieces { hide(&mut part.cells); }
            for (name, value) in &mut d.figures {
                if (!self.rates_ready && matches!(name.as_str(), "Processor" | "Files"))
                    || (now.totals.card.is_none() && name == "Graphics memory") {
                    value.clear();
                }
            }
        }
        let (then_says, then_now) = then.as_ref().map(|t| view::since_then(t, &now)).unwrap_or_default();
        let picture = view::picture(&now, history, end, &self.ask);
        let colours = self.band_colours(&picture);
        let app = detail.as_ref().map(|d| d.app.clone()).unwrap_or_default();
        let id = detail.as_ref().map(|d| d.id.clone()).unwrap_or_default();
        let asks = self.asks.iter().find(|a| detail.as_ref().is_some_and(|d| d.whole && d.keys.iter().any(|k| a.keys.contains(k)))).map(|a| a.keys.clone()).unwrap_or_default();
        // Beside what it's about, or at the bottom once he has gone on to something else.
        let beside = |t: &Trouble| detail.as_ref().is_some_and(|d| d.id == t.id && d.title == t.title && d.keys.iter().any(|k| t.keys.contains(k)));
        let trouble = self.troubles.iter().rev().find(|t| beside(t));
        let (big, say, say_bad) = match (&detail, trouble) {
            (None, _) => Default::default(),
            (_, Some(t)) => (t.big.clone(), t.say.clone(), t.bad),
            _ if !asks.is_empty() => (format!("{app} is still open"), "It may be asking you to save.".into(), false),
            (Some(d), None) => (d.big.clone(), d.say(), d.growing),
        };
        let admin = trouble.is_some_and(|t| !t.admin.is_empty());
        let admin_keys = trouble.map(|t| t.admin.clone()).unwrap_or_default();
        let good = self.said.as_ref().map(|n| (n.id, (n.text.clone(), false, n.way())));
        let elsewhere = || self.troubles.iter().rev().find(|t| !beside(t)).map(|t| (t.note, (t.line(), t.bad, if t.admin.is_empty() { "" } else { "admin" })));
        let failed = || self.failures.last().map(|n| (n.id, (n.text.clone(), true, n.way())));
        let (said_id, said) = good.or_else(|| elsewhere().into_iter().chain(failed()).max_by_key(|(id, _)| *id)).unzip();
        if self.ask.app.is_none() && self.ask.find.is_empty() && !app.is_empty() {
            self.ask.app = Some(id.clone()); // so it stays put when another one grows past it
        }
        let count = view::how_many(&now, &self.ask, &self.jobs);
        let mut sentence = view::sentence(&now, self.ask.metric, &self.verdict);
        if fake::on() {
            sentence.insert_str(0, "Sample readings · ");
        }
        let shown = Shown {
            sentence,
            bad: self.verdict.is_bad(),
            full: self.verdict.is_full(),
            network: if self.rates_ready { view::network(&now) } else { String::new() },
            tabs,
            count: format!("{count} app{}", if count == 1 { "" } else { "s" }),
            held: self.says_held,
            then,
            then_programs,
            then_says,
            then_now,
            processes: if self.ask.find.trim().is_empty() { format!("and Windows, {} processes", now.totals.processes) } else { "found".into() },
            chosen: app.clone(),
            chosen_id: id,
            ids: now.apps.iter().map(|a| (a.name.clone(), a.id.clone())).collect(),
            minutes: match self.ask.range {
                Range::Minute => 60.0,
                r => r.length() as f32,
            },
            times: [3, 2, 1].map(|n| match self.ask.range {
                Range::Minute => format!("{} seconds ago", n * 15),
                r => read::clock((end - r.length() * n / 4) as u64 * 60),
            }),
            end,
            growing: self.verdict.growing().map(|(app, _)| app.to_string()),
            facts: detail.as_ref().map(shown_facts).unwrap_or_default(),
            asks,
            big,
            say,
            say_bad,
            admin,
            admin_keys,
            said,
            said_id: said_id.unwrap_or_default(),
            watch: self.watch.clone(),
            jobs: self.jobs.clone(),
            jobs_status: self.jobs_status,
            jobs_feedback: self.jobs_feedback.clone(),
            stopping_job: self.stopping_job,
            later: self.later.clone(),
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

    /// Nothing went wrong. It takes the place of the last one, and it has a clock of its own.
    fn good(&mut self, text: String, again: Option<Again>) {
        self.posted += 1;
        self.said = Some(Note { id: self.posted, text, about: About::Nothing, again, at: None });
    }

    /// Something failed. It's there until he closes it or it's settled, whatever else comes.
    fn failed(&mut self, about: About, text: String, again: Option<Again>) {
        let same = |n: &Note| n.about == about && n.text == text;
        // Every reading that fails says so again, and the one he's about to close has to stay the same one.
        if about == About::Reading && self.failures.iter().any(same) {
            return;
        }
        self.failures.retain(|n| !same(n));
        self.posted += 1;
        self.failures.push(Note { id: self.posted, text, about, again, at: None });
    }

    fn stuck(&mut self, trouble: Trouble) {
        self.troubles.retain(|t| !(t.id == trouble.id && t.title == trouble.title));
        self.posted += 1;
        self.troubles.push(Trouble { note: self.posted, ..trouble });
    }

    /// What came of something he asked for. It can be about an app he left a while ago, so it only touches its own.
    fn heard(&mut self, did: Did) {
        self.judged = None;
        match did {
            Did::Ended { text, id, again } => {
                if self.ask.app.as_deref() == Some(&id) {
                    self.ask.whole_app();
                }
                self.good(text, again);
            }
            Did::Asks(asked) => {
                self.asks.retain(|a| !a.keys.iter().any(|k| asked.keys.contains(k)));
                self.asks.push(asked);
            }
            Did::Stuck(trouble) => self.stuck(trouble),
            Did::NotOpened { text, id, again } => {
                if self.ask.app.as_deref() == Some(&id) {
                    self.ask.whole_app();
                }
                // When he tried again from a message, this is what that message says now.
                let was = self.failures.iter().position(|n| n.again.is_some() && n.again == again).map(|at| self.failures.remove(at));
                let about = match was {
                    Some(n) => n.about,
                    None if id.is_empty() => About::Nothing,
                    None => About::App(id),
                };
                self.failed(about, text, again);
            }
            Did::Opened(what) => self.failures.retain(|n| n.again.as_ref() != Some(&what)),
            Did::Ran(why) => {
                self.failures.retain(|n| n.about != About::Run);
                if let Some(why) = why {
                    self.failed(About::Run, why, None);
                }
            }
            Did::Said { text, .. } if text.is_empty() => {}
            Did::Said { text, bad: false } => self.good(text, None),
            Did::Said { text, bad: true } => self.failed(About::Nothing, text, None),
        }
    }

    /// He closed the message with this number. One that came since, or was behind it, is still said.
    fn dismissed(&mut self, seen: u64) {
        self.said.take_if(|n| n.id == seen);
        self.troubles.retain(|t| t.note != seen);
        self.failures.retain(|n| n.id != seen);
    }

    /// A message that nothing went wrong goes by itself.
    fn fade(&mut self, now: Instant) {
        self.said.take_if(|n| now.saturating_duration_since(*n.at.get_or_insert(now)) >= SAID_FOR);
    }

    /// He picked an app in the list.
    fn pick(&mut self, id: String) {
        if self.ask.app.as_ref() != Some(&id) {
            self.said = None;
        }
        self.moment = None;
        self.ask.app = Some(id);
        self.ask.whole_app();
    }

    /// Do something to what was on the page when he pressed, on a thread of its own. If something else is there by now,
    /// nothing happens to either of them.
    fn act(&mut self, what: &str, press: Press) {
        let meant = press.meant;
        let tell = self.tell.clone();
        // What to say it beside when it fails. Without one it's said at the bottom.
        let beside = meant.clone();
        let go = move |how: Box<dyn FnOnce() -> Result<Did> + Send>| {
            thread::spawn(move || {
                let did = how().unwrap_or_else(|e| match &beside {
                    Some(d) => Did::Stuck(Trouble::new(d, "That didn't work".into(), &format!("{}.", capital(&e.to_string())))),
                    None => Did::Said { text: capital(&e.to_string()), bad: true },
                });
                let _ = tell.send(Msg::Did(did));
            });
        };
        let quiet = || Did::Said { text: String::new(), bad: false };
        match what {
            "again" => {
                // Only what the message he pressed it on was about.
                let newest = self.said.take_if(|n| n.id == press.said && n.again.is_some()).and_then(|n| n.again);
                let failed = || self.failures.iter().find(|n| n.id == press.said)?.again.clone();
                let Some(again) = newest.or_else(failed) else { return };
                return go(Box::new(move || Ok(open_again(again))));
            }
            // On the right, and at the bottom.
            "admin" | "said-admin" => {
                let pressed = |t: &Trouble| !t.admin.is_empty() && if what == "admin" { t.admin == press.admin } else { t.note == press.said };
                let Some(at) = self.troubles.iter().position(pressed) else { return };
                let trouble = self.troubles.remove(at);
                return go(Box::new(move || end_as_admin(trouble)));
            }
            _ => {}
        }
        let Some(d) = meant else { return };
        if what == "show" && !self.asks.iter().any(|a| a.keys == press.asks) {
            return;
        }
        let app = d.app.clone();
        let tries = matches!(what, "close" | "restart" | "end" | "stop");
        if tries && !self.detail.as_ref().is_some_and(|now| now.same(&d)) {
            let nothing = match what {
                "end" => "ended",
                "stop" => "stopped",
                _ => "closed",
            };
            self.failed(About::App(d.id), format!("{} changed first, so nothing was {nothing}", d.title), None);
            return;
        }
        let again = if d.whole { act::again(d.program.as_deref(), &d.keys) } else { None };
        self.said = None;
        self.troubles.retain(|t| t.bad);
        if tries {
            // Trying again is an answer to what went wrong with it before, and to nothing else.
            self.failures.retain(|n| !matches!(&n.about, About::App(id) if *id == d.id));
            self.troubles.retain(|t| t.id != d.id || t.title != d.title && !t.keys.iter().all(|k| d.keys.contains(k)));
            self.asks.retain(|a| !a.keys.iter().any(|k| d.keys.contains(k)));
        }
        match what {
            "close" | "restart" => {
                let reopen = what == "restart";
                go(Box::new(move || close(&d, again, reopen)));
            }
            "show" => {
                let Some(at) = self.asks.iter().position(|a| a.keys == press.asks) else { return };
                match act::show(&press.asks) {
                    act::Front::Shown => {}
                    act::Front::Closed => {
                        let asked = self.asks.remove(at);
                        self.good(format!("{app} has closed"), asked.again);
                    }
                    act::Front::NoWindow => {
                        self.stuck(Trouble { bad: false, ..Trouble::new(&d, format!("{app} has no window to show"), "It may be by the clock.") });
                    }
                }
            }
            "end" => go(Box::new(move || end(&d, again))),
            "stop" => {
                let Some(root) = d.root else { return };
                go(Box::new(move || stop(&d, root)));
            }
            "folder" => {
                self.troubles.retain(|t| t.id != d.id || t.title != d.title || t.big != "That didn't work");
                let one = d.process.as_ref().filter(|_| !fake::on()).map(|p| p.key);
                let program = match one.map(|k| read::program_of(k, &read::drives())) {
                    Some(None) if one.is_some_and(|k| act::still_running(&[k]).is_ok_and(|k| k.is_empty())) => {
                        self.good(format!("{} has closed", d.title), None);
                        return;
                    }
                    found => found.flatten().or(d.program),
                };
                if let Some(p) = program {
                    go(Box::new(move || act::open_folder(&p).map(|()| quiet())));
                }
            }
            _ => {}
        }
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

/// When it doesn't, the message has the reason and the way to try again.
fn open_again(what: Again) -> Did {
    match act::open_again(&what) {
        Ok(()) => Did::Opened(what),
        Err(e) => Did::NotOpened { text: format!("It didn't open. {}", capital(&e.to_string())), id: String::new(), again: Some(what) },
    }
}

fn already_closed(d: &Detail) -> Did {
    Did::Said { text: format!("{} had already closed", d.title), bad: false }
}

fn close(d: &Detail, again: Option<Again>, reopen: bool) -> Result<Did> {
    let (app, id) = (&d.app, d.id.clone());
    match act::close(&d.keys)? {
        None => return Ok(already_closed(d)),
        Some(0) => return Ok(Did::Stuck(Trouble { bad: false, ..Trouble::new(d, format!("{app} has no window to close"), "Hold to end stops it.") })),
        Some(_) => {}
    }
    let until = Instant::now() + PATIENCE;
    while Instant::now() < until {
        if act::still_running(&d.keys)?.is_empty() {
            if !reopen {
                return Ok(Did::Ended { text: format!("{app} closed"), id, again });
            }
            let why = match &again {
                None => "Rocker couldn't find its program".into(),
                Some(a) => match act::open_again(a) {
                    Ok(()) => return Ok(Did::Ended { text: format!("{app} closed and opened again"), id, again: None }),
                    Err(e) => capital(&e.to_string()),
                },
            };
            return Ok(Did::NotOpened { text: format!("{app} closed and didn't open again. {why}"), id, again });
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(Did::Asks(Asked { app: app.clone(), keys: act::still_running(&d.keys)?, again }))
}

/// What to say when some of it is still there: how many want an administrator, and why the others didn't end.
fn still_there(d: &Detail, done: &act::Ended, word: &'static str) -> Option<Trouble> {
    if done.admin.is_empty() && done.failed.is_empty() {
        return None;
    }
    let all = done.all();
    let whole = done.ended.is_empty();
    let big = if whole { format!("{} is still running", d.title) } else { format!("Part of {} is still running", d.title) };
    let admin = match done.admin.len() {
        0 => String::new(),
        n if n == all.len() => "Ending it needs an administrator.".into(),
        1 => "Ending 1 of its processes needs an administrator.".into(),
        n => format!("Ending {n} of its processes needs an administrator."),
    };
    let say = [admin, reasons(&done.failed, all.len())].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
    // What was on the page, and what it had started since.
    let mut keys = d.keys.clone();
    keys.extend(all.into_iter().filter(|k| !d.keys.contains(k)));
    Some(Trouble { keys, admin: done.admin.clone(), failed: done.failed.clone(), done: word, ..Trouble::new(d, big, &say) })
}

/// "Access is denied." for the only one, and "2 of its processes didn't end. Access is denied." for some of them.
fn reasons(failed: &[(Key, String)], of: usize) -> String {
    let mut why: Vec<String> = Vec::new();
    for (_, w) in failed {
        let w = format!("{}.", capital(w.trim_end_matches('.')));
        if !why.contains(&w) {
            why.push(w);
        }
    }
    match failed.len() {
        0 => String::new(),
        n if n == of => why.join(" "),
        n => format!("{n} of its processes didn't end. {}", why.join(" ")),
    }
}

fn end(d: &Detail, again: Option<Again>) -> Result<Did> {
    let done = act::end(&d.keys)?;
    if done.is_empty() {
        return Ok(already_closed(d));
    }
    Ok(match still_there(d, &done, "ended") {
        Some(trouble) => Did::Stuck(trouble),
        None => Did::Ended { text: format!("{} ended", d.title), id: d.id.clone(), again },
    })
}

fn stop(d: &Detail, root: Key) -> Result<Did> {
    let Some(done) = act::stop_job(root)? else { return Ok(Did::Said { text: format!("{} had already finished", d.title), bad: false }) };
    Ok(match still_there(d, &done, "stopped") {
        Some(trouble) => Did::Stuck(trouble),
        None => Did::Ended { text: format!("{} stopped", d.title), id: d.id.clone(), again: None },
    })
}

/// Decision (26 Dec 2026): only a copy in Program Files asks Windows for administrator rights, or uses them. Windows'
/// question names this program, and any other copy is in a folder where it could have been swapped for another.
fn only_installed() -> Result<()> {
    if fake::folder().is_some() || place::protected() {
        return Ok(());
    }
    Err(Error::Refused("this copy isn't in Program Files, so it never asks for administrator rights. Install it with install.ps1".into()))
}

/// One Windows prompt, for a copy of this program that ends these and nothing else. It's only over when everything it set
/// out to end has gone, and not just the ones that needed an administrator.
fn end_as_admin(trouble: Trouble) -> Result<Did> {
    only_installed()?;
    let me = std::env::current_exe().map_err(|e| Error::Invalid(e.to_string()))?;
    if let Err(e) = act::open(&me.to_string_lossy(), &format!("{END} {}", act::as_words(&trouble.admin)), None, true) {
        // He said No, or Windows couldn't ask. The same ones can still be tried again.
        return Ok(Did::Stuck(Trouble { say: format!("{}.", capital(&e.to_string())), ..trouble }));
    }
    let until = Instant::now() + Duration::from_secs(if fake::on() { 0 } else { 5 });
    while !act::still_running(&trouble.admin)?.is_empty() && Instant::now() < until {
        thread::sleep(Duration::from_millis(100));
    }
    let left = act::still_running(&trouble.keys)?;
    if left.is_empty() {
        return Ok(Did::Said { text: format!("{} {}", trouble.title, trouble.done), bad: false });
    }
    let held = trouble.admin.iter().filter(|k| left.contains(k)).count();
    let mut failed: Vec<(Key, String)> = trouble.failed.into_iter().filter(|f| left.contains(&f.0)).collect();
    // One that opened by itself since, or that nobody had an answer for.
    let known = |k: &Key, failed: &[(Key, String)]| trouble.admin.contains(k) || failed.iter().any(|f| f.0 == *k);
    let new: Vec<Key> = left.iter().copied().filter(|k| !known(k, &failed)).collect();
    failed.extend(new.into_iter().map(|k| (k, "It's still running".to_string())));
    let held = match held {
        0 => String::new(),
        n if n == left.len() => "Windows won't let go of it, even for an administrator.".into(),
        n => format!("Windows won't let go of {n} of its processes, even for an administrator."),
    };
    let say = [held, reasons(&failed, trouble.keys.len())].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
    let big = if left.len() < trouble.keys.len() { format!("Part of {} is still running", trouble.title) } else { trouble.big };
    Ok(Did::Stuck(Trouble { big, say, admin: Vec::new(), failed, ..trouble }))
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

/// A job's own, or a process's. What only helps when something's wrong is behind Details.
fn shown_facts(d: &Detail) -> Vec<(String, String)> {
    match &d.process {
        Some(p) => facts(p, d.details),
        None if d.has_details && !d.details => Vec::new(),
        None => d.facts.clone(),
    }
}

fn facts(p: &Process, details: bool) -> Vec<(String, String)> {
    let mut list = if details {
        vec![("Process ID", p.key.id.to_string()), ("Started", read::when(p.key.born)), ("Threads", p.threads.to_string()), ("Handles", p.handles.to_string())]
    } else {
        vec![("Open since", read::when(p.key.born))]
    };
    if !fake::on() && let Some(path) = read::program_of(p.key, &read::drives()) {
        if let Some(folder) = apps::works_in(p.key.id, &path) {
            list.push(("Working in", folder));
        }
        list.push(("Program", path));
    }
    list.into_iter().map(|(a, b)| (a.into(), b)).collect()
}

/// Ctrl is down, and it's this window he's pressing it in.
fn holds_ctrl() -> bool {
    if let Some(folder) = fake::folder() {
        return folder.join("ctrl.txt").exists();
    }
    let mut whose = 0;
    // SAFETY: a window that has gone has no owner, and the number is this function's own.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut whose) };
    whose == std::process::id() && unsafe { GetAsyncKeyState(VK_CONTROL as i32) } < 0
}

fn work(setup: Setup, inbox: Receiver<Msg>, out: Out, initial: View) {
    #[cfg(not(feature = "released"))]
    if fake::on() && setup.home.join("delay-processes").exists() {
        thread::sleep(Duration::from_secs(2));
    }
    let mut w = Work::new(setup);
    w.view = initial;
    // The first reading has nothing to compare with, so the processor and the files wait for the second.
    let started = Instant::now();
    w.history = History::load(&w.home);
    w.look();
    // Memory and the app list are usable on the first sample. Don't wait for
    // the second sample (rates), graphics driver or icons to open the window.
    if let Some(shown) = w.reading() {
        out.put(shown);
    }
    let mut next = started + Duration::from_millis(120);
    let mut first = true;
    let mut icons = HashSet::new();
    loop {
        let seen = w.view != View::Hidden;
        let wait = if seen { next.saturating_duration_since(Instant::now()) } else { Duration::from_secs(3600) };
        match inbox.recv_timeout(wait) {
            Err(RecvTimeoutError::Timeout) if seen => {
                next = Instant::now() + EVERY;
                // Same readings, same order, so what he's reaching for stays under the mouse. Letting go is seen sooner.
                let held = w.now.is_some() && holds_ctrl();
                if held {
                    next = Instant::now() + LET_GO;
                }
                if w.held && held && w.says_held {
                    continue;
                }
                w.says_held = w.held && held;
                w.held = held;
                if !held {
                    w.look();
                }
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) | Ok(Msg::Stop) => return,
            Ok(Msg::View(view)) => {
                w.view = view;
                if view != View::Page { w.cancel_jobs(); }
                if view == View::Hidden { continue; }
                if !seen {
                    // The tray went on writing while nobody was looking.
                    w.moment = None;
                    (w.history, w.judged) = (History::load(&w.home), None);
                    if w.jobs_view == JobsView::Jobs {
                        w.request_jobs();
                    }
                    w.look();
                    next = Instant::now() + Duration::from_millis(300);
                }
                // Swapping between active views can use the last live sample right away.
            }
            Ok(Msg::Ask(how)) => how(&mut w),
            Ok(Msg::JobStopped(note)) => {
                w.job_stopped(note, w.view == View::Page);
                if !seen { continue; }
            }
            Ok(Msg::Did(did)) => {
                w.heard(did);
                if !seen {
                    continue;
                }
                w.look();
            }
        }
        if w.view == View::Page && let Some(file) = &w.watch_file {
            w.watch = watch::read(file);
        }
        if let Some(shown) = w.reading() {
            let programs = match &shown {
                Reading::Quick(_) => Vec::new(),
                Reading::Page(page) => page.missing_icons(&icons),
            };
            out.put(shown);
            if first {
                // Loading the graphics driver's library takes longer than everything else here, so it waits until there's a page.
                w.reader.open_card();
                (first, next) = (false, Instant::now() + Duration::from_millis(200));
            }
            out.icons(programs, &mut icons);
        }
    }
}

/// Where the reading thread leaves things for the window's thread. The first page is ready before the window is.
#[derive(Clone)]
struct Out {
    shown: Arc<Mutex<Option<Reading>>>,
    ready: Arc<Condvar>,
    ui: Arc<Mutex<Option<Weak<DeskWindow>>>>,
}

impl Out {
    fn put(&self, shown: Reading) {
        *self.shown.lock().expect("nothing panics holding it") = Some(shown);
        self.ready.notify_one();
        let Some(ui) = self.ui.lock().expect("nothing panics holding it").clone() else { return };
        let _ = steady::show(&ui, |ui| with(|t| t.take(&ui)));
    }

    /// One delivery for all the new pictures in this sample.
    fn icons(&self, programs: Vec<String>, tried: &mut HashSet<String>) {
        if programs.is_empty() { return; }
        let ui = self.ui.lock().expect("nothing panics holding it").clone();
        let Some(ui) = ui else { return };
        let pictures: Vec<_> = programs.into_iter().filter(|p| tried.insert(p.clone()))
            .filter_map(|p| app_icon::of(&p).map(|pixels| (p, pixels))).collect();
        if !pictures.is_empty() {
            let _ = steady::show(&ui, move |ui| with(|t| t.add_icons(&ui, pictures)));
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
    windows_last: std::cell::Cell<bool>,
    view: std::cell::Cell<View>,
    has_jobs: bool,
    /// What was on the right when he began to hold, or when he was asked. That's what gets ended, and nothing that has taken
    /// its place on the page.
    meant: RefCell<Option<Detail>>,
}

impl ThisPc {
    /// Starts reading at once, so there's something to show by the time there's a window.
    pub fn start(home: PathBuf, watch_file: Option<PathBuf>, jobs_command: Vec<String>, has_jobs: bool, seen: bool) -> Rc<ThisPc> {
        let (tell, inbox) = channel();
        let out = Out { shown: Arc::default(), ready: Arc::default(), ui: Arc::default() };
        let setup = Setup { home, watch_file, jobs_command, tell: tell.clone() };
        let page = ThisPc {
            tell,
            out: out.clone(),
            worker: RefCell::default(),
            now: RefCell::default(),
            icons: RefCell::default(),
            sized: RefCell::default(),
            long: std::cell::Cell::new(0),
            windows_last: std::cell::Cell::new(false),
            view: std::cell::Cell::new(if seen { View::Page } else { View::Hidden }),
            has_jobs,
            meant: RefCell::default(),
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
        let initial = self.view.get();
        *self.worker.borrow_mut() = Some(thread::spawn(move || work(setup, inbox, out, initial)));
    }

    pub fn finish(&self) {
        let _ = self.tell.send(Msg::Stop);
        if let Some(w) = self.worker.borrow_mut().take() {
            let _ = w.join();
        }
    }

    /// Nothing is read while nobody can see it. The thread itself only starts the first time somebody can.
    pub fn show_view(&self, visible: bool, quick: bool) {
        let view = if !visible { View::Hidden } else if quick { View::Quick } else { View::Page };
        if self.view.replace(view) == view { return; }
        if visible && let Some((setup, inbox)) = LATER.with(|l| l.borrow_mut().take()) {
            return self.begin(setup, inbox);
        }
        let _ = self.tell.send(Msg::View(view));
    }

    fn ask(&self, how: impl FnOnce(&mut Work) + Send + 'static) {
        let _ = self.tell.send(Msg::Ask(Box::new(how)));
    }

    /// Give the first numbers a moment to arrive, so the window doesn't open empty and fill in after. On a PC too busy to
    /// answer in time, it opens anyway.
    pub fn first(&self, ui: &DeskWindow) {
        if self.now.borrow().sentence.is_empty() {
            let slot = self.out.shown.lock().expect("nothing panics holding it");
            drop(self.out.ready.wait_timeout_while(slot, Duration::from_millis(120), |s| s.is_none())
                .expect("nothing panics holding it"));
            self.take(ui);
        }
    }

    /// The newest page there is.
    fn take(&self, ui: &DeskWindow) {
        let next = self.out.shown.lock().expect("nothing panics holding it").take();
        match (self.view.get(), next) {
            (View::Quick, Some(Reading::Quick(tiles))) => {
                let pc = ui.global::<Pc>();
                let says = tiles.says.into_iter().map(|(number, under)| TileWords { number: number.into(), under: under.into() });
                fill(pc.get_tiles(), says.collect(), |m| pc.set_tiles(m));
            }
            (View::Page, Some(Reading::Page(shown))) => self.take_page(ui, *shown),
            _ => {} // A result from the page just left.
        }
    }

    fn take_page(&self, ui: &DeskWindow, shown: Shown) {
        // One that has ended, or that's a different one now, isn't what he's holding for.
        let before = self.meant.borrow().clone().or_else(|| self.now.borrow().detail.clone());
        if before.is_some_and(|b| !shown.detail.as_ref().is_some_and(|d| d.same(&b))) {
            self.let_go(&ui.global::<Pc>());
        }
        // The page picks another app by itself, and its Close is where the last one's was.
        if shown.lost(&self.now.borrow()) {
            crate::decided(ui);
        }
        *self.now.borrow_mut() = Rc::new(shown);
        self.lay_out(ui);
    }

    /// Something else is chosen, so nobody's holding or being asked any more.
    fn let_go(&self, pc: &Pc) {
        *self.meant.borrow_mut() = None;
        pc.set_stopping(false);
        pc.set_ending(false);
        pc.set_choice(pc.get_choice().wrapping_add(1));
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
        pc.set_sample_readings(fake::on());
        pc.set_sentence(s.sentence.as_str().into());
        pc.set_bad(s.bad);
        pc.set_full(s.full);
        pc.set_network(s.network.as_str().into());
        fill(pc.get_tabs(), s.tabs.iter().map(SharedString::from).collect(), |m| pc.set_tabs(m));
        pc.set_metric(Metric::ALL.iter().position(|m| *m == s.ask.metric).unwrap_or(0) as i32);
        pc.set_range(s.ask.range as i32);
        pc.set_note(s.picture.note.as_str().into());
        fill(pc.get_times(), s.times.iter().map(SharedString::from).collect(), |m| pc.set_times(m));
        pc.set_count(s.count.as_str().into());
        pc.set_past(s.ask.range.past().into());
        pc.set_processes(s.processes.as_str().into());
        pc.set_held(s.held);
        self.lay_out_then(&pc, &s);
        pc.set_sort(s.ask.sort as i32);
        pc.set_turned(s.ask.turned);

        let bands = s.picture.bands.iter().zip(&s.colours).map(|(b, colour)| BandLabel {
            name: b.name.as_str().into(),
            now: b.now.as_str().into(),
            colour: *colour as i32,
            chosen: b.app.as_deref() == Some(&s.chosen),
            app: b.app.is_some() && b.now != "Closed",
            growing: b.app.is_some() && b.app == s.growing,
            tip: if b.kind == Some(Kind::Shared) { desk_control::pc::SHARED_TIP } else { "" }.into(),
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
            chosen: r.id == s.chosen_id,
            tip: if r.kind == Kind::Shared { desk_control::pc::SHARED_TIP } else { "" }.into(),
        });
        fill(pc.get_rows(), rows.collect(), |m| pc.set_rows(m));
        let most = (s.rows.len() as i32 - pc.get_fit()).max(0);
        pc.set_from(pc.get_from().min(most));
        self.lay_out_right(&pc, &s);
        let (said, bad, way) = s.said.clone().unwrap_or_default();
        pc.set_said(said.into());
        pc.set_said_id(s.said_id.to_string().into());
        pc.set_said_bad(bad);
        pc.set_said_way(way.into());
        pc.set_has_watch(s.watch.is_some());
        pc.set_finds(s.watch.as_ref().map_or(0, |w| w.open.len() as i32));
        pc.set_version(pc.get_version() + 1);
    }

    /// The moment he clicked on the picture, in place of the chosen app.
    fn lay_out_then(&self, pc: &Pc, s: &Shown) {
        pc.set_then_on(s.then.is_some());
        let Some(t) = &s.then else { return };
        pc.set_then_place(1.0 - s.end.saturating_sub(t.at) as f32 / s.minutes.max(1.0));
        pc.set_then_time(when(s.ask.range, t.at).into());
        pc.set_then_says(s.then_says.as_str().into());
        pc.set_then_sort(t.sort as i32);
        let rows = t.rows.iter().zip(&s.then_programs).zip(&s.then_now).map(|((r, program), now)| ThenLine {
            name: r.name.as_str().into(),
            program: program.as_deref().unwrap_or("").into(),
            plain: self.plain(r.kind, program.as_deref()).into(),
            memory: figure(&r.cells[0]),
            now: figure(now),
            processor: figure(&r.cells[1]),
            files: figure(&r.cells[2]),
        });
        fill(pc.get_then_rows(), rows.collect(), |m| pc.set_then_rows(m));
    }

    fn lay_out_jobs(pc: &Pc, s: &Shown) {
        let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_secs_f64();
        // Capture identity before replacing counts. The first waiting row moves when a job starts.
        let selected = pc.get_jobs_chosen();
        let old_index = pc.get_tab_index();
        let seconds_old = s.jobs.at.and_then(|at| (now as u64).checked_sub(at));
        let display = s.jobs_status.for_display(seconds_old);
        let fresh = matches!(display, JobsStatus::Idle | JobsStatus::Ready);
        let several = s.jobs.several_machines();
        // Decision: `quiet` is only for a queue that doesn't send `reservations`. It leaves out the ones for a part of the PC.
        let quiet = if s.jobs.reservations.sent() { QuietTime::default() } else { quiet_time(&s.jobs, now) };
        let helpers: Vec<_> = s.jobs.jobs.iter().filter(|j| j.is_small_helper()).collect();
        let with_helpers = pc.get_jobs_helpers_shown();
        let held = helpers.iter().filter_map(|j| known(j.ram_gb)).sum::<f64>();
        let held = if held < 0.05 { String::new() } else { format!(", {held:.1} GB") };
        pc.set_jobs_helpers(match helpers.len() {
            0 => String::new(),
            1 => format!("1 small helper{held}"),
            n => format!("{n} small helpers{held}"),
        }.into());
        // A newer queue counts them itself and sends no rows, so there's a line to read and nothing to open.
        pc.set_jobs_helpers_open(!helpers.is_empty());
        if helpers.is_empty() {
            pc.set_jobs_helpers(s.jobs.small_helpers.as_ref().and_then(|h| h.text.as_deref()).map(str::trim).unwrap_or_default().into());
        }
        let mut helper_tip = Vec::new();
        if !helpers.is_empty() {
            for job in helpers.iter().take(3) {
                let name = capital(&job.description());
                let purpose = job.purpose();
                helper_tip.push(if purpose == "No reason given" || purpose.eq_ignore_ascii_case(&name) {
                    name
                } else { format!("{name} · {purpose}") });
            }
            helper_tip.push(if with_helpers { "Hide these rows" } else { "Show each helper in Running" }.to_owned());
        } else if !pc.get_jobs_helpers().is_empty() {
            if let Some(cores) = known(s.jobs.small_helpers.as_ref().and_then(|h| h.cores)).filter(|n| *n >= 0.05) {
                helper_tip.push(format!("{} in use", amounts(Some(cores), None, None, false)));
            }
            helper_tip.push("The queue sent totals only, without names or purposes.".to_owned());
        }
        pc.set_jobs_helpers_tip(helper_tip.join("\n").into());
        // Earliest finish first, then jobs with no estimate, helpers, and the waiting list.
        let group = |j: &desk_control::pc::jobs::Job| if j.waits() { 1 } else if j.is_small_helper() { 2 } else { 0 };
        let mut ordered = s.jobs.ordered();
        ordered.retain(|j| with_helpers || group(j) != 2);
        ordered.sort_by(|a, b| (a.waits(), a.is_small_helper()).cmp(&(b.waits(), b.is_small_helper()))
            .then_with(|| a.expected_end().unwrap_or(f64::INFINITY).total_cmp(&b.expected_end().unwrap_or(f64::INFINITY))));
        let reports_why = ordered.iter().any(|job| job.why.is_some());
        let reports_ram = ordered.iter().any(|job| known(job.reserved_ram_gb).is_some());
        let mut waiting = ordered.iter().filter(|j| j.waits());
        let reason = waiting.next().and_then(|j| j.waiting_on())
            .filter(|why| waiting.all(|j| j.waiting_on() == Some(*why)));
        let next = ordered.iter().copied().find(|j| j.waits());
        // The queue orders running programs by memory use, which changes on
        // each reading. Number twins by start time, with an exact tie breaker.
        let mut by_start = ordered.clone();
        by_start.sort_unstable_by_key(|j| (j.started.unwrap_or(u64::MAX), j.born_100ns, &j.id));
        let mut occurrences = HashMap::new();
        let mut labels = HashMap::new();
        let mut shares = HashMap::new();
        for job in by_start {
            let mut name = job.description();
            let n = occurrences.entry((name.clone(), job.title().or_else(|| job.project()))).or_insert(0);
            *n += 1;
            if *n > 1 { name.push_str(&format!(" ({n})")); }
            labels.insert(&job.id, name);
            if let Some(id) = job.booking() {
                *shares.entry(id).or_insert(0) += 1;
            }
        }
        let mut rank = (0, None);
        let rows: Vec<JobRow> = ordered.iter().copied().map(|j| {
            let running = j.runs();
            let group = group(j);
            if rank.1.is_some_and(|last| last != group) { rank.0 += 1; }
            rank.1 = Some(group);
            let owner = j.whose();
            let machine = j.machine().filter(|_| several).unwrap_or_default();
            let source = j.lead_title().or_else(|| j.title()).or_else(|| j.project()).unwrap_or("Unknown");
            let source = if machine.is_empty() { source.to_owned() } else { format!("{source}, on {machine}") };
            let mut reason = quiet.wait_reason(j);
            if let Some((need, free, floor)) = j.memory_wait()
                && j.waiting_on() == Some("more memory") && free >= 0.0 && floor > 0.0 {
                reason = format!("It needs {} free. {} is available after new starts. That's {} for the job and {} kept free.",
                    gb(Some(need + floor)), gb(Some(free)), gb(Some(need)), gb(Some(floor)));
            }
            let exact = queue_words(j.wait_reason().unwrap_or_default());
            let name = labels.remove(&j.id).unwrap();
            // Older queues show the amount requested from Windows. It isn't
            // the physical memory reserved for a running job.
            let ram = known(j.reserved_ram_gb);
            let shared = j.booking().and_then(|id| shares.get(id)).is_some_and(|n| *n > 1);
            let held = |full| amounts(j.reserved_cpu_threads, ram.or(j.asked_gb), j.reserved_vram_gb.or(j.asked_vram_gb), full);
            let using = |full| if running { amounts(j.cores, j.ram_gb, j.vram_gb.filter(|_| full), full) } else { String::new() };
            // Several jobs that share what's set aside can't each say how much of it is theirs.
            let of = match (known(j.ram_gb), ram.or(known(j.asked_gb))) {
                (Some(used), Some(asked)) if running && !shared && used > 0.0 && asked > 0.0 => {
                    let (now, all) = (gb(Some(used)), gb(Some(asked)).replace(".0 GB", " GB"));
                    let now = if all.ends_with(" GB") { now.trim_end_matches(" GB") } else { &now };
                    let cores = amounts(j.cores, None, None, false);
                    Some((format!("{now} of {all}{}{cores}", if cores.is_empty() { "" } else { ", " }), (used / asked).min(1.0) as f32))
                }
                _ => None,
            };
            let unreserved = running && ram.is_none() && (j.asked == Some(false) || known(j.asked_gb).is_none());
            let (field, cell) = match held(false) {
                // Nothing's set aside for it. What it's using is in the next column.
                _ if unreserved => ("", "–".into()),
                amount if amount.is_empty() => ("", "–".into()),
                amount if j.waits() => ("Wants", amount),
                amount if ram.is_none() => ("Asked for", if reports_ram { format!("asked {amount}") } else { amount }),
                amount if shared => ("Shared", format!("shared {amount}")),
                // Not "reserved": that's what a chat asked for ahead of time, and it has a list of its own.
                amount => ("Set aside", amount),
            };
            let end = j.expected_end();
            let late = end.filter(|end| *end <= now).map(|end| how_long((now - end) as i64));
            let state = if j.paused() { "Paused".into() } else if running { "Running".into() }
                else { j.position().map_or_else(|| "Waiting".into(), |n| format!("Waiting {n}")) };
            let clock = |end: f64| read::job_time(end as u64);
            let short = if let Some((need, free, floor)) = j.memory_wait() {
                let kind = if j.waiting_on() == Some("graphics memory") { "graphics memory" } else { "memory" };
                format!("{} more free {kind}", gb(Some(need + floor - free)))
            } else if let Some((earlier, _)) = j.wait_reason().and_then(|w| w.strip_prefix("line: "))
                .and_then(|w| w.split_once(" asked first")) {
                format!("Its turn after {earlier}")
            } else if j.waits() {
                j.waiting_on().map_or_else(|| reason.clone(), capital)
            } else { String::new() };
            // The estimate and elapsed time belong to the same sample. Don't animate between readings.
            let at = s.jobs.at.unwrap_or(now as u64) as f64;
            let progress = end.and_then(|end| {
                let start = j.since().map(|t| t as f64).or_else(|| known(j.seconds).map(|age| at - age))?;
                (end > start).then(|| ((at - start) / (end - start)).clamp(0.0, 1.0) as f32)
            });
            JobRow {
                id: j.selection().into(),
                place: j.position().map_or_else(String::new, |n| n.to_string()).into(),
                priority: j.priority().into(),
                progress: if late.is_some() { 1.0 } else { progress.unwrap_or(-1.0) },
                short: short.into(),
                label: capital(&name).into(),
                name: j.name().into(),
                source: source.into(),
                why: if reports_why { j.purpose().into() } else { SharedString::new() },
                chat: j.title().unwrap_or_default().into(),
                lead: j.lead_title().unwrap_or_default().into(),
                project: j.project().unwrap_or_default().into(),
                since: j.since().map_or_else(SharedString::new, |start| read::job_time(start).into()),
                until: match (&late, end) {
                    _ if !running => String::new(),
                    _ if j.paused() => "Paused".into(),
                    (Some(over), _) => format!("{over} over"),
                    (None, Some(end)) => clock(end),
                    (None, None) => "Not known".into(),
                }.into(),
                until_words: match (&late, end) {
                    _ if !running || group == 2 => String::new(),
                    _ if j.paused() => String::new(),
                    (Some(_), Some(end)) => clock(end),
                    (_, Some(end)) => clock(end),
                    _ => "No estimate".into(),
                }.into(),
                late: late.is_some() && !j.paused(),
                state: state.into(),
                usual: j.usual().unwrap_or_default().into(),
                verified: j.verified_root().is_some(),
                paused: j.paused(),
                reserved: cell.into(),
                reserved_words: match held(true) {
                    text if j.booked_by.as_deref() == Some("queue") && !text.is_empty() => format!("{text}, set aside by the queue"),
                    text => text,
                }.into(),
                reserved_field: field.into(),
                unreserved,
                shared,
                using: match using(false) { text if text.is_empty() => "–".into(), text => text.into() },
                using_words: using(true).into(),
                share: of.as_ref().map_or(-1.0, |of| of.1),
                of: of.map_or_else(SharedString::new, |of| of.0.into()),
                waits_for: j.waiting_on().map_or_else(|| "Not given".into(), capital).into(),
                group,
                rank: rank.0,
                elapsed: j.age().unwrap_or_else(|| "–".into()).into(),
                exact_reason: if exact == reason.trim_end_matches('.') { reason.as_str().into() } else { exact.into() },
                reason: reason.into(),
                machine: machine.into(),
                owner: if owner.is_empty() { "Owner unknown".into() } else { owner.as_str().into() },
                position: j.timing().into(),
                memory: j.memory_detail().into(),
                waiting: j.waits(),
            }
        }).collect();
        pc.set_jobs_groups(rows.last().map_or(0, |row| row.rank + 1));
        let counts = (rows.len() as i32, rows.iter().filter(|j| j.waiting).count() as i32);
        let paused = rows.iter().filter(|j| j.paused).count() as i32;
        let small = rows.iter().filter(|j| j.group == 2).count() as i32;
        pc.set_jobs_known(s.jobs.has_snapshot());
        pc.set_jobs_paused(paused);
        pc.set_jobs_running(counts.0 - counts.1 - paused - small);
        pc.set_jobs_waiting(counts.1);
        let load = &s.jobs.pc;
        // What's reserved goes first, out of all there is, and then what's in use. An older queue only says the second.
        let held = s.jobs.reserved();
        let of = |n: f64, total: f64| format!("{n:.1} of {total:.1} GB").replace(".0 ", " ");
        let reading = |held: Option<String>, used: String| match held {
            Some(held) => (held, used),
            None if used.is_empty() => ("–".to_owned(), used),
            None => (used, String::new()),
        };
        let memory = load.memory();
        pc.set_jobs_memory_free(memory.map_or_else(SharedString::new, |(_, total)|
            format!("{} free of {}", gb(load.ram_free_gb), gb(Some(total))).into()));
        let (first, then) = reading(held.ram_gb.zip(memory).map(|(n, (_, total))| format!("{} set aside", of(n, total))),
            memory.map_or_else(String::new, |(used, total)| format!("{:.0}% in use, and the aim is {:.0} to {:.0}%", used / total * 100.0, AIM.0, AIM.1)));
        pc.set_jobs_ram_now(memory.map_or_else(|| first.as_str().into(), |(used, total)| format!("{:.0}% full", used / total * 100.0).into()));
        pc.set_jobs_ram_fill(memory.map_or(-1.0, |(used, total)| (used / total) as f32));
        pc.set_jobs_ram_more(memory.map_or_else(SharedString::new, |_| {
            let held = held.ram_gb.map_or_else(String::new, |n| format!(", {} set aside", gb(Some(n)).replace(".0 GB", " GB")));
            format!("aim {:.0} to {:.0}%{held}", AIM.0, AIM.1).into()
        }));
        pc.set_jobs_memory(first.into());
        pc.set_jobs_memory_use(then.into());
        // The sum over the queue's own jobs is far less than all that's running, so the share of the whole PC decides.
        let cores = load.cpu_utilization().zip(load.cores_total.filter(|n| *n > 0))
            .map(|(pct, total)| format!("{:.0} of {total} cores in use", pct / 100.0 * f64::from(total)))
            .or_else(|| load.busy_cores().map(|(busy, total)| format!("{busy:.1} of {total} cores in use")));
        let graphics = load.vram().map(|(used, total)| format!("{} in use", of(used, total)));
        let threads = held.cores.zip(load.cores_total).map(|(n, total)| format!("{n:.0} of {total} cores set aside"));
        let (first, then) = match load.cpu_utilization() {
            Some(pct) if threads.is_none() => (format!("{pct:.0}% busy"), cores.clone().unwrap_or_default()),
            _ => reading(threads, cores.clone().unwrap_or_default()),
        };
        pc.set_jobs_cpu_now(cores.as_deref().unwrap_or(&first).replace("in use", "busy").into());
        let busy = load.cpu_utilization().map(|pct| pct / 100.0).or_else(|| load.busy_cores().map(|(busy, total)| busy / f64::from(total)));
        pc.set_jobs_cpu_fill(busy.map_or(-1.0, |share| share as f32));
        pc.set_jobs_cpu_more(held.cores.filter(|_| cores.is_some()).map_or_else(SharedString::new, |n| format!("{n:.0} set aside").into()));
        pc.set_jobs_cpu(first.into());
        pc.set_jobs_cpu_use(then.into());
        let gpu = [
            load.gpu_utilization().map(|pct| format!("{pct:.0}% busy")).or_else(|| graphics.clone()),
            load.gpu_temp_c.filter(|n| n.is_finite()).map(|n| format!("{n:.0} °C")),
        ].into_iter().flatten().collect::<Vec<_>>().join(", ");
        let (first, then) = reading(held.vram_gb.zip(load.vram_total_gb.filter(|n| *n > 0.0)).map(|(n, total)| format!("{} set aside", of(n, total))), gpu);
        let used = load.vram().map(|(used, total)| of(used, total));
        let reserved = held.vram_gb.filter(|n| *n > 0.0 && used.is_some()).map(|n| format!("{} set aside", gb(Some(n)).replace(".0 GB", " GB")));
        pc.set_jobs_gpu_fill(load.vram().map_or(-1.0, |(used, total)| (used / total) as f32));
        pc.set_jobs_gpu_now(used.as_deref().unwrap_or(&first).into());
        let extra = if used.is_none() { then.clone() } else {
            [load.gpu_utilization().map(|n| format!("{n:.0}% busy")), load.gpu_temp_c.filter(|n| n.is_finite()).map(|n| format!("{n:.0} °C")), reserved]
                .into_iter().flatten().collect::<Vec<_>>().join(", ")
        };
        pc.set_jobs_gpu_more(extra.into());
        pc.set_jobs_gpu(first.into());
        pc.set_jobs_gpu_use(then.into());
        pc.set_jobs_cores(cores.unwrap_or_default().into());
        pc.set_jobs_graphics(graphics.unwrap_or_default().into());
        pc.set_jobs_stopping(s.stopping_job);
        // An old reading can't say it's still open.
        let open = quiet.until.is_none() && quiet.note.starts_with("Open ");
        pc.set_jobs_quiet(if open && !fresh { SharedString::new() } else { quiet.note.as_str().into() });
        Self::lay_out_later(pc, s, now, fresh);
        let mut guidance = quiet.details.clone();
        guidance.extend(s.jobs.reservations_in_order().into_iter().map(|r| SharedString::from(reservation_lines(r, several).join("\n"))));
        // Only when the page shows it too. It says the PC is open, which isn't so once it's old or something else is reserved.
        if !pc.get_holds_last().is_empty() {
            guidance.push(pc.get_holds_last());
        }
        let capacity = queue_capacity(load);
        // Only the matching visible row can name a consumer. A booking isn't measured use.
        let consumer = |metric: fn(&desk_control::pc::jobs::Job) -> Option<f64>, cpu: bool| {
            if several { return None; }
            let (n, row) = ordered.iter().zip(&rows).filter(|(_, row)| !row.waiting)
                .filter_map(|(job, row)| Some((known(metric(job))?, row)))
                .filter(|(n, _)| if cpu { *n >= 0.05 } else { *n > 0.0 })
                .max_by(|a, b| a.0.total_cmp(&b.0))?;
            let amount = if cpu { amounts(Some(n), None, None, false) } else { gb(Some(n)) };
            Some(format!("{} · {amount}", row.label))
        };
        let tip = |first: Option<String>, detail: &str, usage: Option<String>, fallback: &str| -> SharedString {
            let mut lines: Vec<_> = first.into_iter().collect();
            if !detail.is_empty() { lines.push(detail.replace(", ", "\n")); }
            if lines.is_empty() { lines.push(fallback.to_owned()); }
            lines.extend(usage);
            lines.join("\n").into()
        };
        let ram_free = memory.map(|_| pc.get_jobs_memory_free().to_string());
        pc.set_jobs_ram_tip(tip(ram_free, &capacity.ram, consumer(|j| j.ram_gb, false), "The queue didn't report available memory."));
        let idle = load.cpu_utilization().map(|pct| format!("{:.0}% idle across the PC", 100.0 - pct));
        pc.set_jobs_cpu_tip(tip(idle, &capacity.cpu, consumer(|j| j.cores, true), "The queue didn't report spare processor capacity."));
        let free = load.vram().map(|(used, total)| format!("{} free on the card", gb(Some(total - used))));
        pc.set_jobs_gpu_tip(tip(free, &capacity.graphics, consumer(|j| j.vram_gb, false), "The queue didn't report free graphics memory."));
        guidance.extend(queue_guidance(load, &capacity));
        fill(pc.get_jobs_guidance(), guidance, |rows| pc.set_jobs_guidance(rows));
        // An old reading can't say how full the PC is now.
        let current = fresh && s.jobs.has_snapshot() && s.jobs.unknown_states == 0;
        let first = rows.iter().find(|row| row.waiting);
        let name = first.map(|row| capital(&row.label)).unwrap_or_default();
        let exclusive = whole_pc_taken(&s.jobs, now as u64).filter(|_| current);
        let owner = exclusive.map(reservation_owner).unwrap_or_default();
        let purpose = exclusive.and_then(Reservation::purpose).unwrap_or_default();
        pc.set_hold_owner(if owner.eq_ignore_ascii_case(purpose) { "" } else { owner }.into());
        pc.set_hold_purpose(purpose.into());
        let full = if current {
            exclusive.map(|r| whole_pc_text(r, next.map(|_| name.as_str())))
                .unwrap_or_else(|| how_full(load, counts.1, next.map(|job| Next { name: &name, why: job.waiting_on(), short: job.short_of() })))
        } else { String::new() };
        // The top line has the figures already, unless the PC is full or the queue gave none.
        let told = full.contains(" is free for jobs.");
        let summary = match display {
            JobsStatus::Incompatible if s.jobs.has_snapshot() => "The queue format changed. These are the last known jobs.".into(),
            JobsStatus::Incompatible => "Rocker can't read this version of the queue.".into(),
            JobsStatus::Loading { .. } if s.jobs.has_snapshot() => "You're seeing the last known jobs while the queue updates.".into(),
            JobsStatus::Unavailable if s.jobs.has_snapshot() => "The queue didn't update, so you're seeing the last known jobs.".into(),
            JobsStatus::Unavailable => "Rocker couldn't read the queue and will try again automatically.".into(),
            _ if s.jobs.unknown_states > 0 && rows.is_empty() => "Rocker doesn't recognise the status of these jobs.".into(),
            _ if s.jobs.has_snapshot() => jobs_sentence(counts.0 - counts.1 - paused - small, paused, counts.1,
                // The line above already says what the next one waits for.
                reason.filter(|_| full.is_empty())),
            _ => "Checking what's running…".into(),
        };
        pc.set_jobs_next(if full.starts_with("The PC is full") {
            first.map_or_else(SharedString::new, |row| {
                if next.is_some_and(|j| j.memory_wait().is_some()) {
                    format!("The PC is full. {name} is first in line and needs {}.", row.short).into()
                } else { format!("{full} {name} is first in line.").into() }
            })
        } else { SharedString::new() });
        let heading = if !current {
            summary.clone()
        } else if let Some(r) = exclusive {
            whole_pc_text(r, None).replacen("The whole PC is reserved", "PC reserved", 1).trim_end_matches('.').to_owned()
        } else if load.memory().is_some_and(|(used, total)| used / total * 100. >= AIM.0) {
            "PC load  ·  Memory full".into()
        } else if load.cpu_utilization().is_some_and(|cpu| cpu >= AIM.1) {
            "PC load  ·  CPU busy".into()
        } else {
            "PC load".into()
        };
        pc.set_jobs_heading(heading.into());
        pc.set_jobs_summary(summary.into());
        pc.set_jobs_full(full.into());
        pc.set_jobs_why(first.filter(|_| current && !told).map_or_else(String::new, |row| {
            // The reservation's own sentence is in the list just below, so only what's short beside it is said here.
            let reason = if row.reason.starts_with("Reserved for ") {
                row.reason.find(". It needs ").map_or("", |at| &row.reason[at + 2..])
            } else { row.reason.as_str() };
            match reason.strip_prefix("It ") { Some(rest) => format!("{name} {rest}"), None => reason.to_owned() }
        }).into());
        let age = seconds_old.map(|age| how_long(age as i64));
        pc.set_jobs_busy(matches!(s.jobs_status, JobsStatus::Loading { .. }));
        let note = match display {
            JobsStatus::Idle => String::new(),
            JobsStatus::Loading { .. } | JobsStatus::Unavailable | JobsStatus::Incompatible if s.jobs.has_snapshot() =>
                age.map_or_else(|| "Update time unknown".into(), |age| format!("Last update {age} ago")),
            JobsStatus::Loading { .. } => "Updating…".into(),
            JobsStatus::Unavailable | JobsStatus::Incompatible => "Update failed".into(),
            JobsStatus::Ready => age.map_or_else(|| "Update time unknown".into(), |age| format!("Updated {age} ago")),
        };
        pc.set_jobs_note(note.into());
        pc.set_jobs_bad(matches!(s.jobs_status, JobsStatus::Unavailable | JobsStatus::Incompatible));
        pc.set_jobs_empty(matches!(s.jobs_status, JobsStatus::Ready) && rows.is_empty() && s.jobs.unknown_states == 0);
        let fit = pc.get_jobs_fit().max(1);
        let running = counts.0 - counts.1;
        if pc.get_jobs_tab() != 2 && !pc.get_jobs_tab_picked() && !pc.get_jobs_picked() {
            pc.set_jobs_tab(i32::from(running == 0 && counts.1 > 0));
        }
        let found = rows.iter().position(|j| j.id == selected);
        if matches!(s.jobs_status, JobsStatus::Loading { .. }) {
            pc.set_jobs_departed(false);
        } else if !selected.is_empty() && found.is_none() && matches!(s.jobs_status, JobsStatus::Ready) {
            // The first job is chosen by itself, and that one coming and going isn't news.
            pc.set_jobs_departed(s.jobs_feedback.is_empty() && pc.get_jobs_picked());
        }
        let feedback = if !s.jobs_feedback.is_empty() { s.jobs_feedback.as_str() }
            else if s.jobs.unknown_states > 0 && !rows.is_empty() { "Some jobs have an unknown status." }
            else { "" };
        pc.set_jobs_feedback(feedback.into());
        fill(pc.get_jobs_rows(), rows, |m| pc.set_jobs_rows(m));
        let local = if pc.get_jobs_tab() == 2 {
            pc.get_later_index()
        } else {
            if let Some(index) = found {
                pc.set_jobs_tab(i32::from(index as i32 >= running));
            }
            let local = found.map_or(old_index, |i| i as i32 - pc.get_jobs_offset()).clamp(0, (pc.get_tab_count() - 1).max(0));
            pc.set_jobs_index(pc.get_jobs_offset() + local);
            local
        };
        pc.set_jobs_first(local / fit * fit);
    }

    /// Who has the PC, or a part of it, from a queue that says so. An older one has its line above the figures instead.
    fn lay_out_reservations(pc: &Pc, s: &Shown, now: u64, fresh: bool) -> Vec<(u64, LaterRow)> {
        use desk_control::pc::jobs::Sentence;
        let told = &s.jobs.reservations;
        let several = s.jobs.several_machines();
        let mut rows: Vec<_> = s.jobs.reservations_in_order().into_iter().map(|r| (r.starts().unwrap_or(u64::MAX - 1), LaterRow {
            hold: true,
            title: r.title.as_deref().filter(|t| !t.trim().is_empty()).or_else(|| r.text()).unwrap_or_default().into(),
            why: r.purpose().unwrap_or_default().into(),
            chat: r.chat_title().unwrap_or_default().into(),
            lead: r.lead_title().unwrap_or_default().into(),
            owner: r.lead_title().or_else(|| r.chat_title()).or_else(|| r.project()).unwrap_or("Owner unknown").into(),
            machine: r.machine.as_deref().filter(|_| several).unwrap_or_default().into(),
            project: r.project().unwrap_or_default().into(),
            what: r.text().unwrap_or_default().into(),
            from: if r.whole_pc == Some(true) { "The whole PC".into() } else {
                match amounts(r.cores, r.ram_gb, r.vram_gb, false) { text if text.is_empty() => "Not given".into(), text => text.into() }
            },
            status: match r.starts() {
                Some(at) if fresh && at > now && r.state.as_deref() == Some("set") =>
                    format!("Reserved, starts in {}", how_long((at - now) as i64)),
                _ => reserved_when(r, now, fresh),
            }.into(),
            time: reserved_when(r, now, fresh).into(),
            tip: reservation_lines(r, several).join("\n").into(),
            coming: r.state.as_deref() != Some("in_use"),
            ..Default::default()
        })).collect();
        let (note, bad) = match told {
            Told::NotSent => ("", false),
            Told::Unreadable => ("Reservations can't be read right now.", true),
            Told::Rows { damaged, .. } if *damaged > 0 => {
                rows.push((u64::MAX, LaterRow { hold: true, ..cant_be_read(*damaged) }));
                ("", false)
            }
            // An old answer can't say it's open now.
            Told::Rows { .. } if rows.is_empty() => (if fresh { "Open to everyone." } else { "Nothing was reserved at the last update." }, false),
            Told::Rows { rows, damaged: 0 } if fresh && rows.iter().all(|r|
                r.state.as_deref() == Some("set") && r.starts().is_some_and(|at| at > now)) => ("Open to everyone.", false),
            Told::Rows { .. } => ("", false),
        };
        pc.set_holds_sent(told.sent());
        pc.set_holds_note(note.into());
        pc.set_holds_bad(bad);
        // The queue's words end with "and the PC is open to everyone", so an old answer can't repeat them either.
        pc.set_holds_last(last_reservation(&s.jobs).filter(|_| fresh && !note.is_empty() && !bad)
            .map_or_else(SharedString::new, |(at, text)| format!("{at}{text}").into()));
        let last = pc.get_holds_last();
        let since = s.jobs.last_reservation.as_ref().filter(|_| !last.is_empty()).and_then(|entry| {
            let name = entry.text()?.strip_suffix(" is done, and the PC is open to everyone")?;
            Some(format!("since {}, when {name} was done", read::job_time(entry.ended()?)))
        });
        pc.set_holds_since(since.map_or(last, SharedString::from));
        pc.set_holds_head(if fresh {
            let first = s.jobs.reservations_in_order().into_iter().next();
            first.map_or_else(SharedString::new, |r| {
                // A whole-PC booking can be announced as exclusive only when the report is unambiguous.
                if !several && r.whole_pc == Some(true) && note == "Open to everyone."
                    && let (Some(start), Some(end)) = (r.starts(), r.ends()) && start < end
                    && let Some(owner) = r.lead_title().or_else(|| r.chat_title()) {
                    let owner = owner.strip_suffix(" lead").unwrap_or(owner);
                    return format!("The PC is {owner}'s from {} to {}. Until then it's open to everyone.",
                        read::job_time(start), read::job_time(end)).into();
                }
                r.text().unwrap_or_default().into()
            })
        } else { SharedString::new() });
        rows
    }

    /// What's set to start by itself: T3 Code's scheduled messages, and from an older queue the times the PC is reserved.
    fn lay_out_later(pc: &Pc, s: &Shown, now: f64, fresh: bool) {
        use desk_control::pc::jobs::Sentence;
        let several = s.jobs.several_machines();
        let row = |time: String, what: &str, from: &str, more: &[&str]| {
            let what: SharedString = if what.is_empty() { "No name given".into() } else { capital(what).into() };
            LaterRow {
                tip: [&[what.as_str(), from], more].concat().join("\n").into(),
                time: time.into(), title: what.clone(), what, from: from.into(), owner: from.into(),
                amount: "Nothing".into(), ..Default::default()
            }
        };
        let mut rows: Vec<(u64, LaterRow)> = if s.jobs.starts.sent() {
            s.jobs.starts.rows().iter().map(|r| {
                let (text, on) = (r.text().unwrap_or_default(), r.machine.as_deref().filter(|_| several).map(|m| format!("On, {m}")));
                let more = [Some(text), Some("Repeats").filter(|_| r.repeats == Some(true)), on.as_deref(), Some("Nothing is reserved for it")];
                let start = row(text.into(), r.title().unwrap_or_default(), &r.from(), &more.into_iter().flatten().collect::<Vec<_>>());
                (r.starts().unwrap_or(u64::MAX - 1), LaterRow {
                    machine: r.machine.as_deref().filter(|_| several).unwrap_or_default().into(),
                    project: r.project.as_deref().unwrap_or_default().into(),
                    repeats: r.repeats == Some(true),
                    ..start
                })
            }).collect()
        } else {
            s.later.starts.iter().map(|(at, what, from)| {
                (*at, row(read::coming(*at, now as u64), what, if from.is_empty() { "T3 Code" } else { from }, &[]))
            }).collect()
        };
        if let Told::Rows { damaged, .. } = &s.jobs.starts && *damaged > 0 {
            rows.push((u64::MAX, cant_be_read(*damaged)));
        }
        for q in s.jobs.quiet.iter().flatten().filter(|_| !s.jobs.reservations.sent()) {
            let Some((start, end)) = q.upcoming(now).filter(|(start, _)| *start > now) else { continue };
            let long = how_long((end - start) as i64);
            let what = q.purpose().map_or_else(|| format!("Reserved for {long}"), |why| format!("Reserved for {long}: {}", why.trim_end_matches('.')));
            let start_row = row(read::coming(start as u64, now as u64), &what, q.booked_by().unwrap_or("Owner unknown"), &[]);
            rows.push((start as u64, LaterRow {
                hold: true, amount: "The whole PC".into(), lead: q.lead_title().unwrap_or_default().into(),
                project: q.project.as_deref().unwrap_or_default().into(), ..start_row
            }));
        }
        let (note, bad) = match &s.jobs.starts {
            Told::NotSent if s.later.failed => ("Rocker can't read T3 Code's schedule right now.", true),
            Told::NotSent if rows.is_empty() && s.later.known && s.jobs.has_snapshot() => ("Nothing is set to start later.", false),
            Told::NotSent if !cfg!(feature = "jobs") && rows.is_empty() && !s.later.known && s.jobs.has_snapshot() =>
                ("The queue didn't report a schedule.", false),
            Told::Unreadable => ("The queue's schedule can't be read right now.", true),
            Told::Rows { .. } if rows.is_empty() => (if fresh { "Nothing is set to start." } else { "Nothing was set to start at the last update." }, false),
            _ => ("", false),
        };
        pc.set_later_note(note.into());
        pc.set_later_bad(bad);
        rows.extend(Self::lay_out_reservations(pc, s, now as u64, fresh));
        rows.sort_by_key(|(at, _)| *at);
        let selected = pc.get_later_current().id;
        let rows: Vec<_> = rows.into_iter().map(|(at, mut row)| {
            if row.hold && row.amount.is_empty() { row.amount = row.from.clone(); }
            row.when = if row.hold || at >= u64::MAX - 1 {
                row.time.clone()
            } else {
                read::coming(at, now as u64).into()
            };
            row.id = format!("{at}:{}:{}:{}:{}", row.hold, row.machine, row.owner, row.title).into();
            row
        }).collect();
        let index = rows.iter().position(|r| r.id == selected)
            .or_else(|| rows.iter().position(|r| r.hold && !r.time.is_empty())).unwrap_or(0);
        pc.set_later_index(index as i32);
        fill(pc.get_later_rows(), rows, |m| pc.set_later_rows(m));
    }

    fn lay_out_right(&self, pc: &Pc, s: &Shown) {
        let words: fn(&[(String, String)]) -> Vec<Fact> = |l| l.iter().map(|(n, v)| Fact { name: n.as_str().into(), value: v.as_str().into() }).collect();
        // Everything that only belongs to an app goes back to nothing first.
        let clear = |title: &str| {
            pc.set_title(title.into());
            pc.set_under("".into());
            pc.set_summary_in_row(false);
            pc.set_big("".into());
            pc.set_say("".into());
            pc.set_words("".into());
            (pc.set_can_close(false), pc.set_asks(false), pc.set_has_folder(false), pc.set_has_line(false));
            (pc.set_admin(false), pc.set_growing(false), pc.set_has_details(false));
            pc.set_end_says("".into());
            pc.set_stop_text("".into());
        };
        let mut facts = Vec::new();
        let mut figures = Vec::new();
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
                // A selected row already carries the live value. Always keep errors and drill-down context.
                pc.set_summary_in_row(d.under.is_none() && !s.say_bad && s.big == d.big && !d.growing
                    && (!d.span.is_empty() || d.inside.is_none()));
                pc.set_big(s.big.as_str().into());
                pc.set_say(s.say.as_str().into());
                pc.set_say_bad(s.say_bad);
                pc.set_admin(s.admin);
                let mine = matches!(d.kind, Kind::App | Kind::Agents);
                pc.set_can_close(d.whole && mine);
                pc.set_close_says(if d.kind == Kind::Agents { "Its chats may keep running" } else { "It can ask to save first" }.into());
                pc.set_growing(d.growing);
                pc.set_asks(!s.asks.is_empty());
                pc.set_stop_text(d.stop.as_str().into());
                pc.set_stops(d.stops.as_str().into());
                pc.set_stop_says(if d.stops.contains("chat") { "Stops everything it started. The chat stays open" } else { "Stops everything it started" }.into());
                pc.set_end_says(d.end.0.as_str().into());
                pc.set_end_seconds(d.end.1 as i32);
                let mut tip = format!("Hold for {} second{}. {}", d.end.1, if d.end.1 == 1 { "" } else { "s" }, d.end.0);
                if d.end.1 > 1 {
                    tip += ". Unsaved work is lost";
                }
                pc.set_end_tip(tip.into());
                pc.set_end_text(format!("End {}?", d.title).into());
                pc.set_has_folder(d.program.is_some() && !matches!(d.kind, Kind::Shared | Kind::Left | Kind::Windows));
                pc.set_has_details(d.has_details && !d.details);
                pc.set_head(d.head.into());
                figures = d.figures.clone();
                pc.set_has_line(d.line.len() > 1);
                pc.set_span(d.span.as_str().into());
                pc.set_then(d.then.as_str().into());
                pc.set_now(d.now.as_str().into());
                facts = words(&s.facts);
                pieces = d.pieces.clone();
            }
        }
        let pieces = pieces.iter().map(|p| PieceRow {
            name: p.name.as_str().into(),
            more: p.more.as_str().into(),
            short: p.short().into(),
            memory: figure(&p.cells[0]),
            processor: figure(&p.cells[1]),
            graphics: figure(&p.cells[2]),
            files: figure(&p.cells[3]),
            opens: p.opens.is_some(),
        });
        fill(pc.get_pieces(), pieces.collect(), |m| pc.set_pieces(m));
        fill(pc.get_facts(), facts, |m| pc.set_facts(m));
        fill(pc.get_figures(), words(&figures), |m| pc.set_figures(m));
    }

    /// Resolve placeholders against the current sample, since the list can move during extraction.
    /// The graph, the selection, and the rest of the details haven't changed.
    fn add_icons(&self, ui: &DeskWindow, pictures: Vec<(String, app_icon::Pixels)>) {
        use slint::Model;
        self.icons.borrow_mut().extend(pictures);
        let pc = ui.global::<Pc>();
        if self.view.get() != View::Page || pc.get_page() == "jobs" { return; }
        let s = self.now.borrow().clone();
        let ready = |kind, program: Option<&str>| self.plain(kind, program).is_empty();
        let rows = pc.get_rows();
        for (i, r) in s.rows.iter().enumerate() {
            if ready(r.kind, r.program.as_deref()) && let Some(mut row) = rows.row_data(i) && !row.plain.is_empty() {
                row.plain = "".into();
                rows.set_row_data(i, row);
            }
        }
        if let Some(then) = &s.then {
            let rows = pc.get_then_rows();
            for (i, (r, program)) in then.rows.iter().zip(&s.then_programs).enumerate() {
                if ready(r.kind, program.as_deref()) && let Some(mut row) = rows.row_data(i) && !row.plain.is_empty() {
                    row.plain = "".into();
                    rows.set_row_data(i, row);
                }
            }
        }
        if let Some(d) = &s.detail && d.program.as_deref() == Some(pc.get_program().as_str()) && ready(d.kind, d.program.as_deref()) {
            pc.set_plain("".into());
        }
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
        pc.on_job_facts(|job, start, later| job_facts(job, start, later, false));
        pc.on_job_extra(|job, start, later| job_facts(job, start, later, true));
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
        let (px, sc) = (pixels.clone(), scale.clone());
        on!(on_own_line, |t, w, h, _version| {
            let s = t.now.borrow().clone();
            let band = s.picture.bands.iter().position(|b| b.app.as_deref() == Some(&s.chosen)).and_then(|i| s.colours.get(i).copied());
            s.detail.as_ref().map_or_else(Image::default, |d| match band {
                Some(at) => pc_paint::filled(&d.line, now().colours.graph()[at], 2.0 * sc(), 1.0, px(w), px(h)),
                None => pc_paint::line(&d.line, if d.growing { now().colours.bad } else { now().colours.soft }, 2.0 * sc(), true, px(w), px(h)),
            })
        });
        on!(on_app_icon, |t, program, size| {
            let key = (program.to_string(), size.round().clamp(1.0, 8000.0) as usize);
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
            let Some(place) = pc_paint::at(&s.picture, s.minutes, x, y).1.map(|m| s.picture.moments[m].0) else { return };
            t.look_back(Some(s.end - ((1.0 - place) * s.minutes).round() as u32));
        });
        on!(on_then_step, |t, by| {
            t.ask(move |w| {
                let (history, end) = match w.ask.range {
                    Range::Minute => (&w.seconds, history::seconds()),
                    _ => (&w.history, history::now()),
                };
                w.moment = view::step(history, end, w.ask.range, w.moment, by);
            });
        });
        on!(on_then_done, |t| t.look_back(None));
        on!(on_chosen, |t, name| {
            let id = t.now.borrow().ids.iter().find(|(n, _)| *n == name.as_str()).map(|(_, id)| id.clone());
            t.choose(id.unwrap_or_else(|| name.into()));
        });
        on!(on_mean, |t| {
            let detail = t.now.borrow().detail.clone();
            *t.meant.borrow_mut() = detail;
        });
        on!(on_step, |t, by| t.step(by));
        on!(on_metric_picked, |t, n| {
            let metric = Metric::ALL[n.clamp(0, 3) as usize];
            t.go("apps");
            t.ask(move |w| {
                w.ask.metric = metric;
                // Nothing keeps the graphics card's past, so an hour of it is a blank page. A minute fills in as he watches.
                if !w.ranged {
                    w.go_back(if metric == Metric::Graphics { Range::Minute } else { Range::Hour });
                }
                w.ask.sort = [Sort::Memory, Sort::Processor, Sort::Graphics, Sort::Files][n.clamp(0, 3) as usize];
                w.ask.turned = false;
            });
            t.to_top();
        });
        on!(on_range_picked, |t, n| {
            t.ask(move |w| w.go_back([Range::Minute, Range::Hour, Range::Day][n.clamp(0, 2) as usize]));
            t.ask(|w| w.ranged = true);
        });
        on!(on_windows_last, |t, last| {
            if t.windows_last.replace(last) != last {
                t.ask(move |w| w.ask.windows_last = last);
            }
        });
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
            let app = t.now.borrow().chosen_id.clone();
            t.ask(move |w| {
                w.ask.app = Some(app);
                w.ask.details = false;
                match opens {
                    Some(Inside::Part(name, chat)) => w.ask.part = Some((name, chat)),
                    Some(Inside::Job(id)) => w.ask.job = Some(id),
                    Some(Inside::Process(key)) => w.ask.process = Some(key),
                    None => {}
                }
            });
            t.ui(|pc| (pc.set_pieces_from(0), t.let_go(pc)));
        });
        on!(on_back, |t| {
            t.ask(|w| w.ask.back());
            t.ui(|pc| (pc.set_pieces_from(0), t.let_go(pc)));
        });
        on!(on_open_details, |t| {
            let app = t.now.borrow().chosen_id.clone();
            t.ask(move |w| (w.ask.app, w.ask.details) = (Some(app), true));
            t.ui(|pc| t.let_go(pc));
        });
        let weak = ui.as_weak();
        on!(on_do, |t, what| {
            // The next app moves into the place of one that's gone, under the same finger.
            if matches!(what.as_str(), "close" | "restart" | "end" | "stop" | "admin" | "said-admin") && let Some(ui) = weak.upgrade() { crate::decided(&ui); }
            t.act(&what);
        });
        on!(on_said_done, |t| {
            let seen = t.now.borrow().said_id;
            t.ask(move |w| w.dismissed(seen));
        });
        on!(on_page_picked, |t, page| {
            t.go(&page);
            crate::panel::changed();
        });
        on!(on_jobs_step, |t, by| t.ui(|pc| {
            if pc.get_tab_count() == 0 { return; }
            let next = pc.get_tab_index() + by;
            // Up and Down used to cross from running to waiting and back.
            if next < 0 && pc.get_jobs_tab() == 1 && pc.get_active_count() > 0 {
                pc.invoke_switch_list(0);
                pc.invoke_pick_row(pc.get_active_count() - 1);
            } else if next >= pc.get_tab_count() && pc.get_jobs_tab() == 0 && pc.get_jobs_waiting() > 0 {
                pc.invoke_switch_list(1);
                pc.invoke_pick_row(0);
            } else {
                pc.invoke_pick_row(next.clamp(0, pc.get_tab_count() - 1));
            }
            pc.set_jobs_focus(pc.get_tab_index());
        }));
        on!(on_jobs_helpers_picked, |t| t.again());
        on!(on_jobs_stop, |t, id| {
            if t.view.get() == View::Page && t.page() == "jobs" {
                let id = id.to_string();
                t.ask(move |w| w.stop_selected_job(&id));
            }
        });
        on!(on_jobs_refresh, |t| {
            if t.view.get() == View::Page && t.page() == "jobs" {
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
                let why = act::run(&line, admin).err().map(|e| capital(&e.to_string()));
                let _ = tell.send(Msg::Did(Did::Ran(why)));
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
        if self.view.get() != View::Page { return; }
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
        let view = match page {
            "jobs" => JobsView::Jobs,
            "apps" => JobsView::Performance,
            _ => JobsView::Hidden,
        };
        let jobs = view == JobsView::Jobs;
        if jobs && !self.has_jobs {
            return;
        }
        self.ui(|pc| {
            pc.set_page(page.into());
            pc.set_stopping(false);
            pc.set_long_from(0);
        });
        let seen = self.view.get() == View::Page;
        self.ask(move |work| {
            if work.jobs_view == JobsView::Jobs && !jobs || view == JobsView::Hidden {
                work.cancel_jobs();
            }
            work.jobs_view = view;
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

    /// Show what was open at a moment, or go back to now.
    fn look_back(&self, at: Option<u32>) {
        self.ask(move |w| w.moment = at);
        self.ui(|pc| pc.set_then_from(0));
    }

    fn choose(&self, id: String) {
        self.ask(move |w| w.pick(id));
        self.ui(|pc| (pc.set_pieces_from(0), self.let_go(pc)));
    }

    /// One up or down the list, for the arrow keys.
    fn step(&self, by: i32) {
        let s = self.now.borrow().clone();
        let at = s.rows.iter().position(|r| r.id == s.chosen_id).map_or(0, |i| i as i32 + by);
        let Some(row) = s.rows.get(at.max(0) as usize) else { return };
        self.choose(row.id.clone());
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
        // Ending is for what he began to hold on, and everything else for what he's looking at.
        let meant = self.meant.borrow_mut().take();
        let meant = match what.as_str() {
            "end" | "stop" if meant.is_none() => return,
            "end" | "stop" => meant,
            "again" | "admin" | "said-admin" => None,
            _ => s.detail.clone(),
        };
        let (what, press) = (what.to_string(), s.press(meant));
        self.ask(move |w| w.act(&what, press));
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

// Build facts only for the selection. Keeping the main fields in one repeater
// avoids generating the same pair of text controls for every possible field.
fn job_facts(job: JobRow, start: LaterRow, later: bool, extra: bool) -> slint::ModelRc<Fact> {
    let mut rows = Vec::new();
    let mut add = |name: &str, value: &str| {
        if !name.is_empty() && !value.is_empty() {
            rows.push(Fact { name: name.into(), value: value.into() });
        }
    };
    if extra {
        if later {
            add("Project", &start.project);
        } else {
            if job.name != job.label { add("Name", &job.name); }
            add("Since", &job.since);
            add("Project", &job.project);
            add("Queue", &job.priority);
        }
    } else if later {
        add("Sets aside", &start.amount);
        if start.hold { add("Chat", &start.chat); }
        if !start.hold || (start.chat.is_empty() && start.lead.is_empty()) { add("From", &start.owner); }
        add("Lead", &start.lead);
        add("On", &start.machine);
    } else {
        add("Chat", &job.chat);
        add("Lead", &job.lead);
        add("On", &job.machine);
        let mut held = job.reserved_words;
        if job.shared { held.push_str(", for one job across these rows"); }
        add(&job.reserved_field, &held);
        add("Using", &job.using_words);
        add("Usually", &job.usual);
        if job.late || job.progress < 0.0 { add(if job.late { "Due" } else { "Finish" }, &job.until_words); }
    }
    slint::ModelRc::new(slint::VecModel::from(rows))
}

fn figure(c: &Cell) -> Figure {
    Figure { text: c.text.as_str().into(), faint: c.faint }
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

/// "10:24", with the seconds when he's looking at a minute.
fn when(range: Range, at: u32) -> String {
    match range {
        Range::Minute => format!("{}:{:02}", read::clock(at as u64), at % 60),
        _ => read::clock(at as u64 * 60),
    }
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
    use slint::Model;

    #[test]
    fn an_app_that_leaves_the_list_isnt_the_same_as_picking_another() {
        let shown = |chosen: &str, ids: &[&str]| Shown {
            chosen_id: chosen.into(), rows: ids.iter().map(|id| Row {
                id: id.to_string(), name: String::new(), kind: Kind::App, program: None, cells: Default::default(), bar: 0.0, line: Vec::new(), change: String::new(), growing: false }).collect(), ..Shown::default() };
        let was = shown("b", &["a", "b"]);
        assert!(shown("a", &["a"]).lost(&was), "it closed, and the page picked the first one");
        assert!(!shown("a", &["a", "b"]).lost(&was), "he picked another, so his next tap counts");
        assert!(!shown("b", &["a", "b"]).lost(&was));
        assert!(!was.lost(&Shown::default()), "the page just opened");
    }

    #[cfg(feature = "try")]
    #[test]
    fn later_has_the_schedule_and_the_bookings_in_order_and_says_when_it_cant_be_read() {
        i_slint_backend_testing::init_no_event_loop();
        let ui = DeskWindow::new().unwrap();
        let pc = ui.global::<Pc>();
        let jobs = Jobs::read(r#"{"version":1,"jobs":[],"quiet":[
            {"owner":"Sam","why":"Timing check.","start":5000,"end":5720},
            {"owner":"Sam","why":"Running now","start":900,"end":1200}
        ]}"#).unwrap();
        let starts = vec![(4000, "Morning review".into(), "Garden lead".into()), (6000, String::new(), String::new())];
        let mut s = Shown { jobs, later: Later { starts, known: true, failed: false }, ..Shown::default() };
        ThisPc::lay_out_later(&pc, &s, 1000.0, true);
        let rows: Vec<_> = pc.get_later_rows().iter().map(|r| (r.what.to_string(), r.from.to_string())).collect();
        let row = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(rows, [
            row("Morning review", "Garden lead"),
            row("Reserved for 12 min: Timing check", "Sam"),
            row("No name given", "T3 Code"),
        ]);
        assert_eq!(pc.get_later_note(), "");
        pc.set_later_index(2);
        s.later = Later { known: true, failed: true, ..Later::default() };
        ThisPc::lay_out_later(&pc, &s, 1000.0, true);
        assert_eq!((pc.get_later_rows().row_count(), pc.get_later_index()), (1, 0), "the booking stays");
        assert!(pc.get_later_bad() && pc.get_later_note().contains("can't read"));
        s.later.failed = false;
        ThisPc::lay_out_later(&pc, &s, 9000.0, true);
        assert_eq!(pc.get_later_note(), "Nothing is set to start later.");
        s.later.known = false;
        ThisPc::lay_out_later(&pc, &s, 9000.0, true);
        assert_eq!(pc.get_later_note(), "", "it never says nothing's coming before it has looked");
    }

    #[cfg(feature = "try")]
    #[test]
    fn reservations_and_starts_share_one_list_in_time_order() {
        i_slint_backend_testing::init_no_event_loop();
        let ui = DeskWindow::new().unwrap();
        let pc = ui.global::<Pc>();
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        let show = |more: serde_json::Value, jobs_status| {
            let mut data = serde_json::json!({"version":1,"at":now,"jobs":[],"quiet":[{"owner":"Old","reason":"old words","start":now-9,"end":now+900}]});
            data.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            // T3 Code's own list, read here, is never mixed with the queue's.
            let later = Later { starts: vec![(now + 60, "Read here".into(), "Garden".into())], known: true, failed: true };
            ThisPc::lay_out_jobs(&pc, &Shown { jobs: Jobs::read(&data.to_string()).unwrap(), jobs_status, later, ..Shown::default() });
        };
        let rows = |hold: bool| pc.get_later_rows().iter().filter(|r| r.hold == hold).map(|r| [r.what, r.from, r.time].map(|t| t.to_string())).collect::<Vec<_>>();
        let row = |a: &str, b: &str, c: &str| [a.to_string(), b.to_string(), c.to_string()];
        let clock = read::clock;
        show(serde_json::json!({
            "reservations":[
                {"text":"Reserved for Atlas from 23:00 until 23:30","whole_pc":true,"start":now+90000,"end":now+91800,"state":"set"},
                {"text":"Reserved for Index until 22:50","whole_pc":false,"cores":1,"ram_gb":2.5,"vram_gb":0,"start":now-60,"end":now+700,"state":"waiting"},
                {"text":"Reserved for Trestle's demo until 23:12","for":"The first look","whole_pc":false,"cores":8,"ram_gb":6,"vram_gb":6,
                 "start":now-60,"end":now+900,"state":"in_use","chat_info":{"title":"Testing"},"lead":{"title":"Games"},"project":"trestle"},
                {"title":"no sentence"}],
            "starts":[{"title":"weekly tidy","text":"Set to start Thursday at 08:00","start":now+200000,"repeats":true,"chat":null,"project":"Garden"},
                {"title":"Greenhouse","text":"Set to start at 05:00","start":now+20000,"chat":{"title":"Garden lead"}}]
        }), JobsStatus::Ready);
        assert_eq!(pc.get_later_rows().iter().map(|r| r.hold).collect::<Vec<_>>(), [true, true, false, true, false, true]);
        let held = rows(true);
        assert_eq!(held[0], row("Reserved for Trestle's demo until 23:12", "6 GB, 8 cores, 6 GB graphics", &format!("Now, until {}", clock(now + 900))));
        assert_eq!(held[1], row("Reserved for Index until 22:50", "2.5 GB, 1 core", "Not running, holds nobody"));
        assert_eq!((&held[2][0][..], &held[2][1][..]), ("Reserved for Atlas from 23:00 until 23:30", "The whole PC"));
        assert!(held[2][2].ends_with(&format!(" to {}", read::job_time(now + 91800))), "{}", held[2][2]);
        assert_eq!(held[3], row("1 more can't be read", "", ""));
        assert_eq!(pc.get_later_rows().row_data(0).unwrap().tip, "Reserved for Trestle's demo until 23:12\nWhy, The first look\nFrom, Testing\nLead, Games\nProject, trestle");
        assert_eq!((pc.get_holds_note(), pc.get_jobs_quiet()), ("".into(), "".into()), "the old list isn't shown as well");
        assert!(pc.get_jobs_guidance().row_data(0).unwrap().starts_with("Reserved for Trestle's demo"), "the details are in the same order");
        assert_eq!(rows(false), [row("Greenhouse", "Garden lead", "Set to start at 05:00"),
            row("Weekly tidy", "A new chat in Garden", "Set to start Thursday at 08:00")]);
        assert_eq!((pc.get_later_note(), pc.get_later_bad()), ("".into(), false));
        assert!(pc.get_later_rows().row_data(4).unwrap().tip.ends_with("Repeats\nNothing is reserved for it"));
        // The same list again, so what's under the pointer isn't made anew.
        let was = pc.get_later_rows();
        let last = serde_json::json!({"text":"Trestle's demo is done, and the PC is open to everyone","ended":now-60});
        show(serde_json::json!({"reservations":[],"starts":[],"last_reservation":last}), JobsStatus::Ready);
        assert!(was == pc.get_later_rows());
        assert_eq!((pc.get_holds_note(), pc.get_holds_bad()), ("Open to everyone.".into(), false));
        assert_eq!(pc.get_holds_last(), format!("{}, Trestle's demo is done, and the PC is open to everyone", read::job_time(now - 60)));
        let details = || pc.get_jobs_guidance().iter().map(String::from).collect::<Vec<_>>().join("\n");
        assert!(details().contains("open to everyone"));
        assert_eq!(pc.get_later_note(), "Nothing is set to start.");
        show(serde_json::json!({"reservations":[{"title":"Frame timing","text":"Reserved for Frame timing","state":"set",
            "start":now+7200,"end":now+10800,"whole_pc":true,"lead":{"title":"Review lead"}}],
            "starts":[],"last_reservation":last}), JobsStatus::Ready);
        assert!(pc.get_holds_head().starts_with("The PC is Review's from "));
        assert!(pc.get_holds_since().ends_with("when Trestle's demo was done"));
        assert!(pc.get_later_current().status.starts_with("Reserved, starts in "));
        let whole = "Reserved for Frame timing until 23:12";
        let behind = |why: String| serde_json::json!([{"id":"line-1","state":"waiting","place":1,"name":"export","waiting_for":why}]);
        let taken = |whole_pc: bool| serde_json::json!([{"text":whole,"whole_pc":whole_pc,"cores":8,"state":"in_use","start":now-60,"end":now+900}]);
        let load = serde_json::json!({"ram_total_gb":32,"ram_free_gb":20});
        show(serde_json::json!({"pc":load,"reservations":taken(true),"starts":[],"last_reservation":last}), JobsStatus::Ready);
        assert!(!details().contains("open to everyone") && pc.get_holds_last().is_empty(), "somebody has it now");
        let mut named = taken(true);
        named[0]["title"] = serde_json::json!("Release team");
        named[0]["for"] = serde_json::json!("Check the installer");
        show(serde_json::json!({"reservations":named}), JobsStatus::Ready);
        assert_eq!(pc.get_hold_owner(), "Release team");
        assert_eq!(pc.get_hold_purpose(), "Check the installer");
        show(serde_json::json!({"reservations":named}), JobsStatus::Unavailable);
        assert!(pc.get_hold_owner().is_empty() && pc.get_hold_purpose().is_empty());
        named[0]["whole_pc"] = serde_json::json!(false);
        show(serde_json::json!({"reservations":named}), JobsStatus::Ready);
        assert!(pc.get_hold_owner().is_empty() && pc.get_hold_purpose().is_empty());
        show(serde_json::json!({"pc":load,"reservations":taken(true),"starts":[],"last_reservation":last}), JobsStatus::Ready);
        let until = read::job_time(now + 900);
        assert_eq!(pc.get_jobs_full(), format!("The whole PC is reserved until {until}."), "never that it has room");
        show(serde_json::json!({"pc":load,"reservations":taken(true),"starts":[],"jobs":behind(whole.into())}), JobsStatus::Ready);
        assert_eq!((pc.get_jobs_full(), pc.get_jobs_why()), (format!("The whole PC is reserved until {until}. Export is first in line.").into(), "".into()));
        let short = format!("{whole}. This doesn't fit in what's left: RAM: 3.6 GB available; this job requests 8.0 GB");
        show(serde_json::json!({"pc":load,"reservations":taken(false),"starts":[],"jobs":behind(short)}), JobsStatus::Ready);
        assert_eq!(pc.get_jobs_full(), "The PC isn't full. Export is first in line, and it's waiting for a reservation to end.");
        assert_eq!(pc.get_jobs_why(), "Export needs 8.0 GB of memory and only 3.6 GB is free.");
        assert!(pc.get_jobs_rows().row_data(0).unwrap().reason.starts_with(whole), "the details have all of it");
        show(serde_json::json!({"reservations":[],"starts":[],"last_reservation":last}), JobsStatus::Unavailable);
        assert_eq!((pc.get_holds_note(), pc.get_holds_last()), ("Nothing was reserved at the last update.".into(), "".into()));
        assert!(!details().contains("open to everyone"), "the details don't say it either");
        for bad in [serde_json::json!(null), serde_json::json!("soon"), serde_json::json!([7])] {
            show(serde_json::json!({"reservations":bad,"starts":bad}), JobsStatus::Ready);
            assert_eq!((pc.get_holds_note(), pc.get_holds_bad()), ("Reservations can't be read right now.".into(), true));
            assert_eq!((pc.get_later_note(), pc.get_later_bad()), ("The queue's schedule can't be read right now.".into(), true));
            assert_eq!(pc.get_later_rows().row_count(), 0);
        }
        show(serde_json::json!({}), JobsStatus::Ready);
        assert!(!pc.get_holds_sent() && pc.get_jobs_quiet().starts_with("Reserved for old words until "), "an older queue is as it was");
        assert_eq!(pc.get_later_rows().row_data(0).unwrap().what, "Read here");
        assert!(pc.get_later_note().starts_with("Rocker can't read"));
    }

    /// The queue that's in use now sends only the list of reservations for the whole PC.
    #[cfg(feature = "try")]
    #[test]
    fn an_older_queue_says_the_pc_is_open_only_when_it_knows() {
        i_slint_backend_testing::init_no_event_loop();
        let ui = DeskWindow::new().unwrap();
        let pc = ui.global::<Pc>();
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        let note = |quiet: serde_json::Value, jobs_status| {
            let data = serde_json::json!({"version":1,"at":now,"jobs":[],"quiet":quiet});
            ThisPc::lay_out_jobs(&pc, &Shown { jobs: Jobs::read(&data.to_string()).unwrap(), jobs_status, ..Shown::default() });
            pc.get_jobs_quiet().to_string()
        };
        let later = serde_json::json!({"why":"checks","start":now + 600,"end":now + 900});
        assert_eq!(note(serde_json::json!([]), JobsStatus::Ready), "Open to everyone.");
        assert!(note(serde_json::json!([later]), JobsStatus::Ready).starts_with("Open to everyone until "));
        for failed in [JobsStatus::Unavailable, JobsStatus::Incompatible, JobsStatus::Loading { was_ready: false }] {
            assert_eq!(note(serde_json::json!([]), failed), "", "an old reading");
            assert_eq!(note(serde_json::json!([later]), failed), "", "an old reading");
        }
        for damaged in [serde_json::json!({"why":"checks","start":now}), serde_json::json!({"why":"checks","start":now + 9,"end":now}),
            serde_json::json!({"why":"checks","start":1,"end":253_402_300_800_u64})] {
            assert_eq!(note(serde_json::json!([damaged]), JobsStatus::Ready), "A reservation can't be read right now.");
            assert_eq!(note(serde_json::json!([damaged, later]), JobsStatus::Ready), "A reservation can't be read right now.");
        }
    }

    #[test]
    fn a_reservation_that_ended_doesnt_keep_the_whole_pc() {
        let taken = |end: u64| Jobs::read(&serde_json::json!({"version":1,"jobs":[],"reservations":[
            {"text":"Reserved","whole_pc":true,"state":"in_use","start":1000,"end":end}]}).to_string()).unwrap();
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        assert!(whole_pc_taken(&taken(now + 600), now).is_some());
        assert!(whole_pc_taken(&taken(now - 3), now).is_none());
    }

    #[test]
    fn a_reservation_says_when_without_calling_an_old_one_current() {
        let r = |state: &str, start: f64, end: f64| Reservation { state: Some(state.into()), start: Some(start), end: Some(end), ..Default::default() };
        let now = 1_798_500_000;
        let at = |s: f64| read::clock(s as u64);
        let (soon, end) = (now as f64 + 60.0, now as f64 + 900.0);
        assert_eq!(reserved_when(&r("in_use", 5.0, end), now, true), format!("Now, until {}", at(end)));
        assert_eq!(reserved_when(&r("in_use", 5.0, now as f64 - 1.0), now, false), "Should be over");
        assert_eq!(reserved_when(&r("in_use", 5.0, now as f64 - 1.0), now, true), "Should be over", "the next reading is up to 20 seconds away");
        assert_eq!(reserved_when(&r("in_use", 5.0, end), now, false), format!("Until {}", at(end)), "it may have been cancelled since");
        assert!(reserved_when(&r("set", soon, end), now, true).ends_with(&format!(" to {}", at(end))));
        assert_eq!(reserved_when(&r("something new", 5.0, end), now, true), format!("Until {}", at(end)));
        assert_eq!(reserved_when(&Reservation::default(), now, true), "Not given");
    }

    #[test]
    fn jobs_quiet_time_uses_the_queues_fractional_seconds_and_expires() {
        let jobs = Jobs::read(r#"{"version":1,"jobs":[],"quiet":[
            {"owner":"Second","reason":"checks","start":200.1,"end":300.9,"chat":"b"},
            {"owner":"First","reason":"timing","start":100.2,"end":195.8,"chat":"a"}
        ]}"#).unwrap();
        let next = quiet_time(&jobs, 99.0);
        assert_eq!(next.details.len(), 2);
        assert!(next.note.starts_with("Open to everyone until ") && next.until.is_none());
        assert!(next.details[0].starts_with("Reserved for timing from "));
        let active = quiet_time(&jobs, 100.2);
        assert!(active.note.starts_with("Reserved for timing until ") && active.note.ends_with(" Booked by First."));
        let mut waiting = desk_control::pc::jobs::Job {
            state: Some("waiting".into()), waiting_for: Some("RAM: short".into()), ..Default::default()
        };
        assert_eq!(next.wait_reason(&waiting), "There isn't enough free memory.");
        assert_eq!(active.wait_reason(&waiting), next.wait_reason(&waiting));
        waiting.waiting_for = Some("quiet: time booked".into());
        // Who has the PC and from when, never that it's a time to stay off it.
        assert_eq!(next.wait_reason(&waiting), format!("The queue doesn't know how long this job will take, and the PC is reserved from {}.", read::job_time(100)));
        waiting.usual_s = Some(720.0);
        assert!(next.wait_reason(&waiting).starts_with("It might not finish before the PC is reserved at "));
        assert!(active.wait_reason(&waiting).starts_with("The PC is reserved until "));
        assert_eq!(jobs_sentence(17, 0, 2, waiting.waiting_on()), "17 jobs are running and 2 are waiting for a reservation to end.");
        assert_eq!(quiet_time(&jobs, 195.8).details.len(), 1);
        assert_eq!(quiet_time(&jobs, 300.9).note, "Open to everyone.");
        let unknown = quiet_time(&Jobs::read(r#"{"version":1,"jobs":[],"quiet":null}"#).unwrap(), 99.0);
        assert!(unknown.details.is_empty() && unknown.note.is_empty());
    }

    #[test]
    fn jobs_dates_say_today_then_the_weekday_then_the_date() {
        let now = 1_800_000_000;
        let same = (now..now + 86400).step_by(3600).find(|at| read::clock(*at).starts_with("09:")).unwrap();
        assert_eq!(read::coming(same + 60, same), format!("Today, {}", read::clock(same + 60)));
        let next = read::coming(same + 172800, same);
        assert!(next.split_once(", ").unwrap().0.chars().all(char::is_alphabetic), "{next}");
        let later = read::coming(same + 864000, same);
        assert!(later.split_once(", ").unwrap().0.chars().any(|c| c.is_ascii_digit()), "{later}");
    }

    #[test]
    fn jobs_details_group_identical_limits_and_reasons() {
        let jobs = Jobs::read(r#"{"version":1,"jobs":[],"pc":{
            "slots":{"gaming":0,"play":0,"compile":1},
            "slot_reasons":{"gaming":"quiet: booked","play":"quiet: booked","compile":"quiet: booked"}
        }}"#).unwrap();
        let lines = queue_guidance(&jobs.pc, &queue_capacity(&jobs.pc));
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], "Estimated starts by type\nBuild 1, Game 0");
        assert_eq!(lines[1], "Build, Game, reserved: booked");
    }

    #[cfg(not(feature = "jobs"))]
    #[test]
    fn portable_jobs_require_a_current_report_and_keep_the_last_good_rows() {
        let home = std::env::temp_dir().join(format!("rocker-queue-{}-{}", std::process::id(),
            std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()));
        std::fs::create_dir(&home).unwrap();
        let path = home.join("jobs.json");
        let mut w = Work::new(Setup {
            home: home.clone(), watch_file: None, tell: channel().0, jobs_command: Vec::new(),
        });
        assert!(jobs_file(&home).is_none());
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        let current = serde_json::json!({"version":1,"at":now,"jobs":[
            {"id":"line-1","name":"Render","state":"waiting","waiting_for":"memory","place":1}
        ]});
        std::fs::write(&path, current.to_string()).unwrap();
        assert_eq!(jobs_file(&home).as_ref(), Some(&path));
        w.jobs_view = JobsView::Jobs;
        w.request_jobs();
        assert!(matches!(w.jobs_status, JobsStatus::Ready));
        assert_eq!(w.jobs.jobs[0].id, "line-1");
        for data in [r#"{"version":1,"jobs":[]}"#, r#"{"version":1,"at":1,"jobs":[]}"#, "{"] {
            std::fs::write(&path, data).unwrap();
            w.request_jobs();
            assert!(matches!(w.jobs_status, JobsStatus::Unavailable));
            assert_eq!(w.jobs.jobs.len(), 1);
        }
        std::fs::write(&path, r#"{"version":2,"jobs":[]}"#).unwrap();
        w.request_jobs();
        assert!(matches!(w.jobs_status, JobsStatus::Incompatible));
        std::fs::remove_file(path).unwrap();
        w.request_jobs();
        assert!(matches!(w.jobs_status, JobsStatus::Unavailable));
        std::fs::remove_dir(home).unwrap();
    }

    #[test]
    fn jobs_stop_result_survives_a_trip_to_another_page() {
        let mut work = Work::new(Setup {
            home: PathBuf::new(), watch_file: None, tell: channel().0, jobs_command: Vec::new(),
        });
        for seen in [false, true] {
            work.jobs_view = JobsView::Performance;
            work.stopping_job = true;
            work.job_stopped("Rocker couldn't stop that job.".into(), seen);
            assert!(!work.stopping_job);
            work.request_jobs();
            work.jobs_view = JobsView::Jobs;
            work.request_jobs();
            assert_eq!(work.jobs_feedback, "Rocker couldn't stop that job.");
            work.request_jobs();
            assert!(work.jobs_feedback.is_empty());
        }
    }

    #[test]
    fn jobs_stop_refuses_a_reused_number_even_with_the_same_name_and_start_second() {
        let mut work = Work::new(Setup {
            home: PathBuf::new(), watch_file: None, tell: channel().0, jobs_command: Vec::new(),
        });
        work.jobs_view = JobsView::Jobs;
        work.jobs_status = JobsStatus::Ready;
        work.jobs = Jobs::read(r#"{"version":1,"jobs":[
            {"id":"4294967039-1798272000","born_100ns":"134427456000000001","state":"running","name":"Example"}
        ]}"#).unwrap();
        let selected = work.jobs.jobs[0].selection();
        work.jobs.jobs[0].born_100ns = Some(134427456000000002);
        work.stop_selected_job(&selected);
        assert!(!work.stopping_job && work.jobs_feedback.contains("can't verify"));
        work.jobs_status = JobsStatus::Unavailable;
        let selected = work.jobs.jobs[0].selection();
        work.stop_selected_job(&selected);
        assert!(!work.stopping_job);
    }

    #[cfg(feature = "jobs")]
    #[test]
    fn jobs_refresh_only_while_needed_and_a_missing_program_can_retry() {
        let mut work = Work::new(Setup {
            home: PathBuf::new(), watch_file: None, tell: channel().0,
            jobs_command: vec![std::env::current_exe().unwrap().join("missing.exe").to_string_lossy().into_owned()],
        });
        assert!(!work.jobs_needed());
        work.jobs_view = JobsView::Jobs;
        work.ask_jobs();
        assert!(matches!(work.jobs_status, JobsStatus::Unavailable));
        let first = work.jobs_asked.unwrap();
        work.ask_jobs();
        assert_eq!(work.jobs_asked, Some(first));
        let due = first - ASK_JOBS;
        work.jobs_asked = Some(due);
        work.ask_jobs();
        assert!(work.jobs_asked.unwrap() > due);
        work.jobs_view = JobsView::Hidden;
        work.ask.find = "test".into();
        work.jobs_asked = Some(due);
        work.ask_jobs();
        assert_eq!(work.jobs_asked, Some(due));
        work.jobs_view = JobsView::Performance;
        assert!(work.jobs_needed());
    }

    #[cfg(feature = "try")]
    #[test]
    fn jobs_acceptance_keeps_the_selected_job_visible_across_pages_and_queue_changes() {
        i_slint_backend_testing::init_no_event_loop();
        let ui = DeskWindow::new().unwrap();
        let pc = ui.global::<Pc>();
        pc.set_jobs_fit(6);
        let long = "x".repeat(500);
        let mut data: Vec<_> = (1..=39).rev().map(|n| serde_json::json!({
            "id":format!("line-{n}"), "state":"waiting", "place":n, "name":long,
            "waiting_for":format!("RAM: {n} GB"), "seconds":12, "usual_s":90
        })).collect();
        data.push(serde_json::json!({"id":"11-30","state":"running","name":"build_code","ram_gb":0.01}));
        let jobs = Jobs::read(&serde_json::json!({"version":1,"jobs":data}).to_string()).unwrap();
        let mut s = Shown { jobs, jobs_status: JobsStatus::Ready, ..Shown::default() };
        ThisPc::lay_out_jobs(&pc, &s);
        let rows = pc.get_jobs_rows();
        assert_eq!(rows.row_count(), 40);
        assert!(rows.row_data(0).unwrap().why.is_empty(), "legacy provider without a purpose field");
        assert_eq!(rows.row_data(0).unwrap().using, "11 MB");
        assert_eq!(rows.row_data(0).unwrap().label, "Build code");
        assert_eq!(rows.row_data(1).unwrap().exact_reason, "RAM: 1 GB");
        assert_eq!(rows.row_data(39).unwrap().exact_reason, "RAM: 39 GB");
        assert_eq!(rows.row_data(39).unwrap().name.as_str(), long);
        assert_ne!(rows.row_data(38).unwrap().label, rows.row_data(39).unwrap().label);
        assert_eq!(rows.row_data(39).unwrap().usual, "1 min");
        assert_eq!(pc.get_jobs_summary(), "1 job is running and 39 are waiting for more memory.");
        pc.invoke_switch_list(1);
        pc.set_jobs_index(39);
        ThisPc::lay_out_jobs(&pc, &s);
        assert_eq!(pc.get_jobs_first(), 36);
        s.jobs.jobs[0].place = Some(1);
        ThisPc::lay_out_jobs(&pc, &s);
        assert_eq!(pc.get_jobs_first(), 0);
        assert_eq!(pc.get_jobs_chosen(), "line-39");
        s.jobs.jobs.truncate(1);
        ThisPc::lay_out_jobs(&pc, &s);
        assert_eq!(pc.get_jobs_waiting(), 1);
        assert_eq!(pc.get_jobs_running(), 0);
        pc.set_jobs_picked(true);
        s.jobs.jobs.clear();
        ThisPc::lay_out_jobs(&pc, &s);
        assert!(pc.get_jobs_chosen().is_empty());
        assert!(pc.get_jobs_departed());
        assert!(pc.get_jobs_empty());
    }

    #[cfg(feature = "try")]
    #[test]
    fn jobs_acceptance_distinguishes_requests_from_shared_reservations_and_remembers_twins() {
        i_slint_backend_testing::init_no_event_loop();
        let ui = DeskWindow::new().unwrap();
        let pc = ui.global::<Pc>();
        let jobs = Jobs::read(r#"{"version":1,"jobs":[
            {"id":"2-56","name":"tests","state":"running","started":56,"asked":true,"asked_gb":8.25},
            {"id":"1-50","name":"tests","state":"running","started":50,"asked":true,"asked_gb":8.25},
            {"id":"3-70","name":"preview","state":"running","started":70,"asked":false,"asked_gb":null},
            {"id":"line-4","state":"waiting","asked":true,"asked_gb":5.6,"place":1}
        ]}"#).unwrap();
        let mut s = Shown { jobs, jobs_status: JobsStatus::Ready, ..Shown::default() };
        ThisPc::lay_out_jobs(&pc, &s);
        let selected = pc.get_jobs_current();
        assert_eq!(selected.reserved_field, "Asked for");
        assert_eq!(selected.reserved, "8.2 GB");
        assert!(selected.since.contains(','), "previous dates need more than a clock");
        assert_eq!(selected.label, "Tests (2)");
        assert_eq!(pc.get_jobs_rows().row_count(), 3, "a small helper is only counted");
        assert_eq!(pc.get_jobs_helpers(), "1 small helper");
        assert_eq!(pc.get_jobs_rows().row_data(2).unwrap().reserved_field, "Wants");
        for row in &mut s.jobs.jobs[..2] {
            row.booking_id = Some("a".into());
            row.reserved_ram_gb = Some(2.0);
        }
        s.jobs.jobs.swap(0, 1);
        ThisPc::lay_out_jobs(&pc, &s);
        assert_eq!(pc.get_jobs_index(), 1);
        assert_eq!(pc.get_jobs_chosen(), "2-56");
        assert_eq!(pc.get_jobs_current().label, "Tests (2)");
        for i in [0, 1] {
            let row = pc.get_jobs_rows().row_data(i).unwrap();
            assert!(row.shared);
            assert_eq!(row.reserved, "shared 2 GB");
            assert_eq!(row.reserved_words, "2 GB of memory");
        }
        assert_eq!(pc.get_jobs_rows().row_data(2).unwrap().reserved, "5.6 GB");
        assert_eq!(s.jobs.reserved().ram_gb, Some(2.0), "two rows of one job hold it once");
        s.jobs.jobs.remove(0);
        ThisPc::lay_out_jobs(&pc, &s);
        assert_eq!(pc.get_jobs_current().id, "2-56");
        assert!(!pc.get_jobs_current().shared);
        assert!(!pc.get_jobs_departed());
    }

    #[cfg(feature = "try")]
    #[test]
    fn jobs_acceptance_preserves_last_snapshot_and_exact_queue_reason() {
        i_slint_backend_testing::init_no_event_loop();
        let ui = DeskWindow::new().unwrap();
        let pc = ui.global::<Pc>();
        for jobs_status in [JobsStatus::Idle, JobsStatus::Loading { was_ready: false }, JobsStatus::Unavailable] {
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
            "line": "1 running, 1 waiting",
            "jobs": [
                {"id": "fake-1", "name": "Texture atlas", "state": "running", "seconds": 23, "ram_gb": 4.1, "asked_gb": 5.2,
                 "reserved_ram_gb":3.6, "reserved_commit_gb":5.2, "why":"Prepare an image", "lead":{"title":"Review"},
                 "cores": 2.5, "vram_gb": 0.5, "asked_vram_gb": 1},
                {"id": "line-2", "name": "Archive export", "state": "waiting", "seconds": 41, "ram_gb": 2, "asked_gb": 12.0,
                 "reserved_ram_gb":8, "lead":{"title":"Fixture owner"},
                 "place": 1, "chat": {"title": "Fixture owner"}, "project": "Sample project",
                 "waiting_for": "RAM: 5.0 GB available; this job requests 8.0 GB"}
            ]
        }"#).unwrap();
        let mut shown = Shown { jobs, jobs_status: JobsStatus::Ready, ..Shown::default() };
        ThisPc::lay_out_jobs(&pc, &shown);
        assert_eq!(pc.get_jobs_memory(), "3.6 of 32 GB set aside");
        assert_eq!(pc.get_jobs_memory_use(), "62% in use, and the aim is 85 to 90%");
        assert_eq!(pc.get_jobs_full(), "The PC is full, with its processor 100% busy.");
        assert_eq!(pc.get_jobs_heading(), "PC load  ·  CPU busy");
        assert_eq!(pc.get_jobs_summary(), "1 job is running and 1 is waiting.");
        assert_eq!(pc.get_jobs_why(), "Archive export needs 8.0 GB of memory and only 5.0 GB is free.");
        assert_eq!(pc.get_jobs_cpu(), "100% busy");
        assert_eq!(pc.get_jobs_gpu(), "48% busy");
        assert_eq!(pc.get_jobs_graphics(), "11 of 12 GB in use");
        assert_eq!(pc.get_jobs_cores(), "24 of 24 cores in use");
        assert_eq!(pc.get_jobs_cpu_tip(), "0% idle across the PC\n1.0 core short after jobs start\n2.0 cores kept free\nTexture atlas · 2.5 cores");
        assert_eq!(pc.get_jobs_gpu_tip(), "1.0 GB free on the card\n2.0 GB short after what's set aside\n1.0 GB kept free\nTexture atlas · 0.5 GB");
        assert_eq!(pc.get_jobs_ram_tip(), "12.0 GB free of 32.0 GB\nTexture atlas · 4.1 GB");
        let guidance = pc.get_jobs_guidance();
        assert_eq!(guidance.row_data(0).unwrap(), "Processor, 1.0 core short after jobs start, 2.0 cores kept free");
        assert_eq!(guidance.row_data(1).unwrap(), "Graphics memory, 2.0 GB short after what's set aside, 1.0 GB kept free");
        assert_eq!(guidance.row_data(2).unwrap(), "Ollama, 1 process, 3.3 cores busy, 5.4 GB RAM");
        assert_eq!(guidance.row_data(3).unwrap(), "Estimated starts by type\nBuild 0");
        assert_eq!(guidance.row_data(4).unwrap(), "Build, CPU: queue backpressure");
        assert_eq!(pc.get_jobs_running(), 1);
        assert_eq!(pc.get_jobs_waiting(), 1);
        let running = pc.get_jobs_rows().row_data(0).unwrap();
        assert_eq!(running.why, "Prepare an image");
        assert_eq!(running.reserved, "3.6 GB, 1 GB graphics");
        assert_eq!(running.reserved_words, "3.6 GB of memory, 1 GB of graphics memory");
        assert_eq!(running.lead, "Review");
        assert!(running.usual.is_empty());
        assert_eq!(running.until, "Not known");
        assert_eq!(running.using, "4.1 GB, 2.5 cores");
        assert_eq!(running.using_words, "4.1 GB of memory, 2.5 cores, 0.5 GB of graphics memory");
        let waiting = pc.get_jobs_rows().row_data(1).unwrap();
        assert_eq!(waiting.why, "No reason given");
        assert!(waiting.lead.is_empty());
        assert!(waiting.using_words.is_empty() && waiting.until.is_empty());
        assert_eq!(waiting.owner, "Fixture owner, Sample project");
        assert_eq!(waiting.position, "First in line, waiting 41 s");
        assert!(waiting.memory.is_empty());
        assert_eq!(waiting.reason, "It needs 8.0 GB of memory and only 5.0 GB is free.");
        assert_eq!(waiting.exact_reason, "RAM: 5.0 GB available; this job requests 8.0 GB");
        assert_eq!((waiting.reserved.as_str(), waiting.reserved_field.as_str()), ("8 GB", "Wants"));
        assert_eq!(waiting.waits_for, "More memory");
        pc.invoke_switch_list(1);
        pc.set_jobs_index(1);
        shown.jobs_status = JobsStatus::Loading { was_ready: true };
        shown.jobs.at = Some(std::time::UNIX_EPOCH.elapsed().unwrap().as_secs() - 15);
        ThisPc::lay_out_jobs(&pc, &shown);
        assert!(pc.get_jobs_busy());
        assert_eq!(pc.get_jobs_summary(), "1 job is running and 1 is waiting.");
        assert!(pc.get_jobs_note().starts_with("Updated "));
        shown.jobs_status = JobsStatus::Loading { was_ready: false };
        ThisPc::lay_out_jobs(&pc, &shown);
        assert!(pc.get_jobs_summary().contains("last known jobs"));
        assert!(pc.get_jobs_note().starts_with("Last update "));
        shown.jobs_status = JobsStatus::Loading { was_ready: true };
        shown.jobs.at = Some(std::time::UNIX_EPOCH.elapsed().unwrap().as_secs() - 30);
        ThisPc::lay_out_jobs(&pc, &shown);
        assert!(pc.get_jobs_summary().contains("last known jobs"));
        assert!(pc.get_jobs_note().starts_with("Last update "));
        assert_eq!(pc.get_jobs_current().id, "line-2");
        shown.jobs_status = JobsStatus::Incompatible;
        ThisPc::lay_out_jobs(&pc, &shown);
        assert!(pc.get_jobs_summary().contains("format changed"));
        assert!(pc.get_jobs_full().is_empty(), "an old reading can't say how full the PC is");
        assert!(pc.get_jobs_bad());
        shown.jobs_status = JobsStatus::Unavailable;
        ThisPc::lay_out_jobs(&pc, &shown);
        assert!(pc.get_jobs_known());
        assert_eq!(pc.get_jobs_chosen(), "line-2");
        assert_eq!(pc.get_jobs_rows().row_count(), 2);
        assert!(pc.get_jobs_note().starts_with("Last update "));
        assert_eq!(pc.get_jobs_cpu(), "100% busy");
        assert_eq!(pc.get_jobs_gpu(), "48% busy");
        assert_eq!(pc.get_jobs_graphics(), "11 of 12 GB in use");
        assert_eq!(pc.get_jobs_cores(), "24 of 24 cores in use");
        assert!(pc.get_jobs_bad());
        assert!(!pc.get_jobs_empty());
        shown.jobs_status = JobsStatus::Ready;
        shown.jobs.at = Some(u64::MAX);
        shown.jobs.jobs[0].paused = Some(true);
        shown.jobs.jobs[0].ram_gb = Some(2.25);
        shown.jobs.jobs[0].commit_gb = Some(6.0);
        ThisPc::lay_out_jobs(&pc, &shown);
        assert_eq!(pc.get_jobs_note(), "Update time unknown");
        assert_eq!((pc.get_jobs_running(), pc.get_jobs_paused(), pc.get_jobs_waiting()), (0, 1, 1));
        let paused = pc.get_jobs_rows().row_data(0).unwrap();
        assert_eq!(paused.state, "Paused");
        assert_eq!(paused.memory, "2.25 GB in use, 6.00 GB set aside by Windows");
        shown.jobs.jobs.clear();
        ThisPc::lay_out_jobs(&pc, &shown);
        assert!(pc.get_jobs_known());
        assert_eq!((pc.get_jobs_running(), pc.get_jobs_waiting()), (0, 0));
        assert!(pc.get_jobs_empty());
        assert!(pc.get_jobs_chosen().is_empty());
        shown.jobs = Jobs::read(r#"{"version": 1, "jobs": [], "pc": {"gpu_util_pct": null}}"#).unwrap();
        ThisPc::lay_out_jobs(&pc, &shown);
        assert_eq!(pc.get_jobs_cpu(), "–");
        assert_eq!(pc.get_jobs_gpu(), "–");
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
        show(r#"{"version":1,"jobs":[],"pc":{
            "cores_busy":2.5,"cores_total":8,"cpu_pct":null,"starting_cpu_threads":1,
            "gpu_util_pct":null,"vram_used_gb":3,"vram_total_gb":8,"coming_vram_gb":null,
            "model_server":{"processes":1,"cores":null,"vram_gb":null}
        }}"#);
        assert_eq!(pc.get_jobs_cpu(), "2.5 of 8 cores in use");
        assert_eq!(pc.get_jobs_gpu(), "3 of 8 GB in use");
        assert_eq!(pc.get_jobs_guidance().row_count(), 1);
        assert_eq!(pc.get_jobs_guidance().row_data(0).unwrap(), "Ollama, 1 process");

        show(r#"{"version":1,"jobs":[],"pc":{
            "cpu_pct":25,"cores_busy":null,"cores_total":8,"starting_cpu_threads":1,
            "gpu_util_pct":60,"gpu_temp_c":51,"vram_total_gb":8,"vram_used_gb":null,
            "shared_gpu_gb":4,"coming_vram_gb":0
        }}"#);
        assert_eq!(pc.get_jobs_cpu(), "25% busy");
        assert_eq!(pc.get_jobs_gpu(), "60% busy, 51 °C");
        assert_eq!(pc.get_jobs_guidance().row_count(), 1);
        assert_eq!(pc.get_jobs_guidance().row_data(0).unwrap(), "Processor, 5.0 cores free after jobs start");

        show(r#"{"version":1,"jobs":[],"pc":{
            "cpu_pct":0,"cores_busy":0,"cores_total":8,"gpu_util_pct":0,
            "vram_used_gb":0,"vram_total_gb":8,"coming_vram_gb":0,"shared_gpu_gb":4
        }}"#);
        assert_eq!(pc.get_jobs_cpu(), "0% busy");
        assert_eq!(pc.get_jobs_gpu(), "0% busy");
        assert_eq!(pc.get_jobs_graphics(), "0 of 8 GB in use");
        assert_eq!(pc.get_jobs_cores(), "0 of 8 cores in use");
        assert_eq!(pc.get_jobs_guidance().row_count(), 1);
        assert_eq!(pc.get_jobs_guidance().row_data(0).unwrap(), "Graphics memory, 8.0 GB free after what's set aside");

        show(r#"{"version":1,"jobs":[],"pc":{
            "cpu_pct":-1,"cores_busy":-1,"cores_total":8,"starting_cpu_threads":0,
            "gpu_util_pct":101,"vram_used_gb":9,"vram_total_gb":8,"coming_vram_gb":0
        }}"#);
        assert_eq!(pc.get_jobs_cpu(), "–");
        assert_eq!(pc.get_jobs_gpu(), "–");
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
        let waiting = rows.row_data(2).unwrap();
        assert!(waiting.using_words.is_empty());
        assert_eq!(waiting.reserved, "3 GB graphics");
        let paused = rows.row_data(1).unwrap();
        assert_eq!(paused.state, "Paused");
        assert_eq!(paused.memory, "2.00 GB in use, 5.00 GB set aside by Windows");
        assert_eq!(paused.until, "Paused");
        assert_eq!(paused.using_words, "2 GB of memory, 1.5 GB of graphics memory");
        let idle = rows.row_data(0).unwrap();
        assert!(idle.using_words.is_empty());

        pc.set_jobs_index(1);
        shown.jobs = Jobs::read(r#"{"version":1,"jobs":[
            {"id":"42-100","state":"running","paused":false,"cores":1.5,
             "vram_gb":null,"asked_vram_gb":2,"shared_gpu_gb":4}
        ]}"#).unwrap();
        ThisPc::lay_out_jobs(&pc, &shown);
        assert_eq!((pc.get_jobs_running(), pc.get_jobs_paused(), pc.get_jobs_waiting()), (1, 0, 0));
        assert_eq!(pc.get_jobs_chosen(), "42-100");
        let resumed = pc.get_jobs_rows().row_data(0).unwrap();
        assert_eq!(resumed.state, "Running");
        assert_eq!(resumed.using, "1.5 cores");
        assert!(resumed.memory.is_empty());
    }

    #[test]
    fn the_top_line_says_whether_the_pc_is_full_and_what_is_next() {
        let load = |free: f64, cpu: f64| Load { ram_total_gb: Some(32.0), ram_free_gb: Some(free), cpu_pct: Some(cpu), ..Load::default() };
        let mut next = Some(Next { name: "Archive export", why: Some("more memory"), short: None });
        assert_eq!(how_full(&load(3.2, 40.0), 2, next), "The PC is full, with 90% of its memory in use.");
        assert_eq!(how_full(&load(12.0, 96.0), 2, next), "The PC is full, with its processor 96% busy.");
        assert_eq!(how_full(&load(12.0, 40.0), 2, next), "The PC isn't full. Archive export is first in line, and it's waiting for more memory.");
        next.as_mut().unwrap().short = Some((8.4, 8.39));
        assert_eq!(how_full(&load(12.0, 40.0), 2, next), "The PC isn't full. Archive export is first in line, but it needs 8.4 GB and 8.3 GB is free for jobs.");
        next = Some(Next { name: "Scene", why: Some("graphics memory"), short: Some((8.0, 7.89)) });
        assert_eq!(how_full(&load(12.0, 40.0), 1, next), "The PC isn't full. Scene is first in line, but it needs 8.0 GB of graphics memory and 7.8 GB is free for jobs.");
        assert_eq!(how_full(&load(12.0, 40.0), 0, None), "The PC has room, and nothing is waiting.");
        assert_eq!(how_full(&Load::default(), 2, next), "", "it never guesses");
    }

    #[cfg(feature = "try")]
    #[test]
    fn jobs_acceptance_puts_the_earliest_finish_first_and_says_until_when() {
        i_slint_backend_testing::init_no_event_loop();
        let ui = DeskWindow::new().unwrap();
        let pc = ui.global::<Pc>();
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        let jobs = Jobs::read(&serde_json::json!({"version":1,"pc":{"ram_total_gb":32,"ram_free_gb":12,"cores_total":24,"cpu_pct":50,"vram_total_gb":12},"jobs":[
            {"id":"1-50","name":"small one","state":"running","asked":true,"reserved_ram_gb":2,"reserved_cpu_threads":4,"expected_end":now+600,
             "bookings":[{"booking_id":"a","reserved_ram_gb":2,"reserved_cpu_threads":4}]},
            {"id":"2-50","name":"helper","state":"running","asked":false,"ram_gb":0.02,"cores":0.0},
            {"id":"3-50","name":"busy script","state":"running","asked":false,"ram_gb":0.4,"cores":1.2},
            {"id":"4-50","name":"big one","state":"running","asked":true,"reserved_ram_gb":8.4,"reserved_vram_gb":8,"expected_end":now-300,
             "bookings":[{"booking_id":"b","reserved_ram_gb":8.4,"reserved_vram_gb":8,"reserved_cpu_threads":1}]},
            {"id":"line-5","name":"later one","state":"waiting","asked":true,"reserved_ram_gb":6,"waiting_for":"RAM: short"}
        ]}).to_string()).unwrap();
        let s = Shown { jobs, jobs_status: JobsStatus::Ready, ..Shown::default() };
        ThisPc::lay_out_jobs(&pc, &s);
        let rows = || pc.get_jobs_rows().iter().map(|r| (r.label.to_string(), r.reserved.to_string(), r.group, r.rank)).collect::<Vec<_>>();
        let row = |a: &str, b: &str, group, rank| (a.to_string(), b.to_string(), group, rank);
        let mut all = vec![row("Big one", "8.4 GB, 8 GB graphics", 0, 0), row("Small one", "2 GB, 4 cores", 0, 0),
            row("Busy script", "–", 0, 0), row("Later one", "6 GB", 1, 1)];
        assert_eq!(rows(), all);
        assert_eq!((pc.get_jobs_groups(), pc.get_jobs_running(), pc.get_jobs_waiting()), (2, 3, 1));
        let late = pc.get_jobs_rows().row_data(0).unwrap();
        assert!(late.late && late.until == "5 min over");
        assert!(!pc.get_jobs_rows().row_data(1).unwrap().late);
        assert_eq!(pc.get_jobs_memory(), "10.4 of 32 GB set aside");
        assert_eq!((pc.get_jobs_cpu(), pc.get_jobs_cpu_use()), ("5 of 24 cores set aside".into(), "12 of 24 cores in use".into()));
        assert_eq!(pc.get_jobs_gpu(), "8 of 12 GB set aside");
        pc.set_jobs_helpers_shown(true);
        ThisPc::lay_out_jobs(&pc, &s);
        all.insert(3, row("Helper", "–", 2, 1));
        all[4].3 = 2;
        assert_eq!(rows(), all);
        assert_eq!(pc.get_jobs_running(), 3, "a helper isn't counted as a job");
        assert!(pc.get_jobs_helpers_open());
        assert!(pc.get_jobs_helpers_tip().contains("Helper"));
        assert!(pc.get_jobs_helpers_tip().contains("Hide these rows"));

        // A newer queue sets room aside for a job that never asked, and counts the small helpers itself.
        let jobs = Jobs::read(&serde_json::json!({"version":1,"small_helpers":{"count":13,"ram_gb":0.2,"cores":0.1,"text":"13 small helpers, 0.2 GB"},"jobs":[
            {"id":"3-50","name":"busy script","state":"running","asked":false,"booked_by":"queue","reserved_ram_gb":2,"ram_gb":1.4},
            {"id":"5-50","name":"just started","state":"running","asked":null,"booked_by":null,"ram_gb":0.6}
        ]}).to_string()).unwrap();
        let s = Shown { jobs, jobs_status: JobsStatus::Ready, ..Shown::default() };
        ThisPc::lay_out_jobs(&pc, &s);
        assert_eq!(rows(), [row("Busy script", "2 GB", 0, 0), row("Just started", "–", 0, 0)]);
        assert_eq!(pc.get_jobs_rows().row_data(0).unwrap().reserved_words, "2 GB of memory, set aside by the queue");
        assert_eq!(pc.get_jobs_helpers(), "13 small helpers, 0.2 GB");
        assert!(pc.get_jobs_helpers_tip().contains("0.1 cores in use"));
        assert!(pc.get_jobs_helpers_tip().contains("totals only"));
        assert!(!pc.get_jobs_helpers_tip().contains("Hide these rows"));
        assert!(!pc.get_jobs_helpers_open(), "there's no list of them to open");
    }

    #[test]
    fn first_reading_shows_memory_without_inventing_rates() {
        on_stand_ins(|w, _, _| {
            assert!(w.seconds.moments.is_empty());
            w.now.as_mut().unwrap().totals.card = None;
            let initial = w.shown().unwrap();
            assert!(!initial.tabs[0].is_empty() && initial.tabs[1..].iter().all(String::is_empty));
            assert!(initial.network.is_empty() && !initial.rows.is_empty());
            assert!(initial.rows.iter().all(|r| r.cells[1..].iter().all(|c| c.text.is_empty())));
            let d = initial.detail.unwrap();
            assert!(d.busy.is_none() && d.pieces.iter().all(|p| p.cells[1..].iter().all(|c| c.text.is_empty())));
            for sort in [Sort::Processor, Sort::Files, Sort::Graphics] {
                w.ask.sort = sort;
                assert!(w.shown().is_none());
            }
            w.ask.sort = Sort::Memory;
            w.look();
            assert!(!w.shown().unwrap().tabs[1].is_empty());
            assert_eq!(w.seconds.moments.len(), 1);
        });
    }

    #[cfg(feature = "try")]
    #[test]
    fn quick_and_running_handover_keeps_samples_and_rejects_late_layouts() {
        let home = crate::stand_ins();
        i_slint_backend_testing::init_no_event_loop();
        let ui = DeskWindow::new().unwrap();
        let pc = ui.global::<Pc>();
        let desk = ui.global::<crate::Desk>();
        let wide = ui.global::<crate::Wide>();
        let page = ThisPc::start(home, None, vec![], false, false);
        // Leave the event loop disconnected. Take each delivery on this test thread.
        let receive = |quick| {
            let slot = page.out.shown.lock().unwrap();
            let (mut slot, timeout) = page.out.ready.wait_timeout_while(slot, Duration::from_secs(3), |r| {
                !matches!((quick, r), (true, Some(Reading::Quick(_))) | (false, Some(Reading::Page(_))))
            }).unwrap();
            assert!(!timeout.timed_out());
            slot.take().unwrap()
        };
        desk.set_top(6);
        wide.set_on(true);
        page.show_view(true, true);
        let first = receive(true);
        let Reading::Quick(tiles) = &first else { unreachable!() };
        assert!(!tiles.says[0].0.is_empty());
        assert!(tiles.says[1].0.is_empty());
        *page.out.shown.lock().unwrap() = Some(first);
        page.take(&ui);
        assert_eq!(pc.get_tiles().row_count(), 3);
        assert_eq!(pc.get_rows().row_count(), 0);
        let late = receive(true);
        let Reading::Quick(tiles) = &late else { unreachable!() };
        assert!(!tiles.says[1].0.is_empty());
        desk.set_top(1);
        page.show_view(true, false);
        let full = receive(false);
        *page.out.shown.lock().unwrap() = Some(late);
        page.take(&ui);
        assert!(pc.get_tiles().row_data(1).unwrap().number.is_empty());
        *page.out.shown.lock().unwrap() = Some(full);
        page.take(&ui);
        assert!(pc.get_rows().row_count() > 0);
        assert!(!pc.get_tabs().row_data(1).unwrap().is_empty());
        let version = pc.get_version();
        desk.set_panel("setup".into());
        assert!(ui.get_under_settings());
        page.show_view(!ui.get_under_settings(), false);
        let (check, answer) = channel();
        page.ask(move |w| check.send(w.reading().is_none() && !w.jobs_needed()).unwrap());
        assert!(answer.recv_timeout(Duration::from_secs(2)).unwrap());
        page.take(&ui);
        assert_eq!(pc.get_version(), version);
        wide.set_on(false);
        assert!(!ui.get_under_settings());
        page.show_view(!ui.get_under_settings(), false);
        let late = receive(false);
        page.show_view(true, true);
        let quick = receive(true);
        *page.out.shown.lock().unwrap() = Some(late);
        page.take(&ui);
        assert_eq!(pc.get_version(), version);
        *page.out.shown.lock().unwrap() = Some(quick);
        page.take(&ui);
        assert!(!pc.get_tiles().row_data(1).unwrap().number.is_empty());
        page.finish();
    }

    #[cfg(feature = "try")]
    #[test]
    fn arriving_icons_only_replace_matching_placeholders() {
        let home = crate::stand_ins();
        i_slint_backend_testing::init_no_event_loop();
        let ui = DeskWindow::new().unwrap();
        let pc = ui.global::<Pc>();
        let page = ThisPc::start(home, None, vec![], false, false);
        page.view.set(View::Page);
        on_stand_ins(|w, _, _| {
            let mut s = w.shown().unwrap();
            for (i, r) in s.rows.iter_mut().take(3).enumerate() {
                r.program = Some(format!("app{i}"));
                r.kind = if i == 2 { Kind::Shared } else { Kind::App };
            }
            let detail = s.detail.as_mut().unwrap();
            detail.kind = Kind::App;
            detail.program = Some("app0".into());
            page.take_page(&ui, s);
        });
        let version = pc.get_version();
        let plain = |i| pc.get_rows().row_data(i).unwrap().plain;
        assert_eq!(plain(0), "app");
        assert_eq!(pc.get_plain(), "app");
        let icon = || app_icon::Pixels { size: 1, rgba: vec![0; 4] };
        page.add_icons(&ui, vec![("app0".into(), icon()), ("app2".into(), icon()), ("gone".into(), icon())]);
        assert!(plain(0).is_empty() && pc.get_plain().is_empty());
        assert_eq!(plain(1), "app");
        assert_eq!(plain(2), "lock");
        assert_eq!(pc.get_version(), version);
        let mut history = Shown::default();
        history.then_programs = vec![Some("closed".into()), None, Some("known".into())];
        assert_eq!(history.missing_icons(&HashSet::from(["known".into()])), ["closed"]);
    }

    thread_local! {
        /// How much of sent.log was there before this test.
        static SENT_BEFORE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// The page's worker on stand-ins, one test at a time because they share what goes wrong.
    fn on_stand_ins(test: impl FnOnce(&mut Work, &Receiver<Msg>, &std::path::Path)) {
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let folder = crate::stand_ins();
        let _ = std::fs::remove_file(folder.join("refuse.txt"));
        // The other tests write in the same log and count its lines, so it stays, and this one reads from here on.
        SENT_BEFORE.set(std::fs::metadata(folder.join("sent.log")).map_or(0, |m| m.len() as usize));
        let (tell, heard) = channel();
        let mut w = Work::new(Setup { home: folder.clone(), watch_file: None, jobs_command: Vec::new(), tell });
        w.look();
        w.shown().unwrap();
        test(&mut w, &heard, &folder);
    }

    fn choose(w: &mut Work, app: &str, process: Option<Key>) -> Detail {
        (w.ask.app, w.ask.process) = (Some(app.into()), process);
        w.shown().unwrap().detail.unwrap()
    }

    fn answer(heard: &Receiver<Msg>) -> Did {
        match heard.recv_timeout(Duration::from_secs(10)) {
            Ok(Msg::Did(did)) => did,
            _ => panic!("nothing came back"),
        }
    }

    fn held(d: &Detail) -> Press {
        Press { meant: Some(d.clone()), ..Press::default() }
    }

    fn sent(folder: &std::path::Path) -> String {
        let all = std::fs::read(folder.join("sent.log")).unwrap_or_default();
        let new = String::from_utf8_lossy(all.get(SENT_BEFORE.get()..).unwrap_or_default());
        new.lines().filter(|line| line.starts_with("pc ") || line.contains(END)).map(|line| format!("{line}\n")).collect()
    }

    #[test]
    fn only_what_he_held_for_is_ended() {
        on_stand_ins(|w, heard, folder| {
            let firefox = choose(w, "Firefox", None);
            let tab = choose(w, "Firefox", Some(firefox.keys[0]));
            assert_eq!(tab.keys, [firefox.keys[0]]);
            // The tab ended while he held, and the page went back to the whole app.
            choose(w, "Firefox", None);
            w.act("end", held(&tab));
            assert!(heard.try_recv().is_err() && !sent(folder).contains("pc end"), "{}", sent(folder));
            assert!(w.failures.last().unwrap().text.contains("nothing was ended"));
            // The arrows moved to another app.
            choose(w, "Steam", None);
            for what in ["end", "close", "restart"] {
                w.act(what, held(&firefox));
            }
            assert!(heard.try_recv().is_err() && sent(folder).is_empty(), "{}", sent(folder));
            // The very same one, and exactly it.
            choose(w, "Firefox", Some(tab.keys[0]));
            w.act("end", held(&tab));
            assert!(matches!(answer(heard), Did::Ended { .. }));
            assert_eq!(sent(folder).trim(), format!("pc end {}", act::as_words(&tab.keys)));
        });
    }

    #[test]
    fn what_did_not_end_says_why_and_which() {
        on_stand_ins(|w, heard, folder| {
            let d = choose(w, "Firefox", None);
            let (one, two) = (act::as_words(&d.keys[..1]), act::as_words(&d.keys[1..2]));
            let trouble = |did| if let Did::Stuck(t) = did { t } else { panic!("it says it all went well") };
            // Nobody blames an administrator for something else.
            std::fs::write(folder.join("refuse.txt"), format!("failed {one} It didn't end within 5 seconds\n")).unwrap();
            let t = trouble(end(&d, None).unwrap());
            assert_eq!(t.say, "1 of its processes didn't end. It didn't end within 5 seconds.");
            assert_eq!((t.big.as_str(), t.admin.len(), t.failed[0].0), ("Part of Firefox is still running", 0, d.keys[0]));
            let job = Detail { title: "Sample job".into(), root: Some(d.keys[0]), keys: vec![d.keys[0]], ..d.clone() };
            let t = trouble(stop(&job, d.keys[0]).unwrap());
            assert_eq!((t.big.as_str(), t.say.as_str()), ("Sample job is still running", "It didn't end within 5 seconds."));
            assert!(t.admin.is_empty() && !t.say.contains("administrator"));
            std::fs::write(folder.join("refuse.txt"), format!("admin {one}\n")).unwrap();
            let t = trouble(stop(&job, d.keys[0]).unwrap());
            assert_eq!((t.say.as_str(), &t.admin[..]), ("Ending it needs an administrator.", &d.keys[..1]));
            // Both at once, and an administrator only helps with one of them.
            std::fs::write(folder.join("refuse.txt"), format!("admin {one}\nfailed {two} Access is denied\n")).unwrap();
            let t = trouble(end(&d, None).unwrap());
            assert_eq!(t.say, "Ending 1 of its processes needs an administrator. 1 of its processes didn't end. Access is denied.");
            let t = trouble(end_as_admin(t).unwrap());
            assert_eq!((t.big.as_str(), t.say.as_str()), ("Part of Firefox is still running", "1 of its processes didn't end. Access is denied."));
            assert!(sent(folder).contains(&format!("{END} {one}")), "only the one that needs it: {}", sent(folder));
            // And when that was all of it, it's over.
            std::fs::write(folder.join("refuse.txt"), format!("admin {one}\n")).unwrap();
            let t = trouble(end(&d, None).unwrap());
            assert!(matches!(end_as_admin(t).unwrap(), Did::Said { bad: false, .. }));
            // He says No, and the same ones can be tried again.
            std::fs::write(folder.join("refuse.txt"), format!("admin {one}\nopen you said No to the administrator prompt\n")).unwrap();
            let t = trouble(end(&d, None).unwrap());
            let t = trouble(end_as_admin(t).unwrap());
            assert!(t.admin == d.keys[..1] && t.say.contains("said No"), "{}", t.say);
            // It had gone before anything was asked of it.
            let gone: String = d.keys.iter().map(|k| format!("closed {}\n", act::as_words(&[*k]))).collect();
            std::fs::write(folder.join("refuse.txt"), gone).unwrap();
            for did in [end(&d, None).unwrap(), close(&d, None, false).unwrap()] {
                assert!(matches!(did, Did::Said { ref text, bad: false } if text == "Firefox had already closed"));
            }
            w.asks = vec![Asked { app: "Firefox".into(), keys: d.keys.clone(), again: None }];
            let press = w.shown().unwrap().press(Some(d));
            w.act("show", press);
            assert_eq!(w.said.as_ref().unwrap().text, "Firefox has closed");
            assert!(heard.try_recv().is_err());
        });
    }

    #[test]
    fn a_button_is_only_for_what_it_was_shown_with() {
        on_stand_ins(|w, heard, folder| {
            let steam = choose(w, "Steam", None);
            let firefox = choose(w, "Firefox", None);
            let (s, f) = (act::as_words(&steam.keys), act::as_words(&firefox.keys[..1]));
            // Steam's failure arrives between the page being drawn for Firefox and his press.
            std::fs::write(folder.join("refuse.txt"), format!("admin {f}\nadmin {s}\n")).unwrap();
            w.heard(end(&firefox, None).unwrap());
            let shown = w.shown().unwrap();
            assert!(shown.admin && shown.admin_keys == firefox.keys[..1]);
            w.heard(end(&steam, None).unwrap());
            w.act("admin", shown.press(None));
            answer(heard);
            assert!(w.troubles.iter().any(|t| t.id == steam.id), "Steam's is still there to press");
            assert!(sent(folder).contains(&format!("{END} {f}")) && !sent(folder).contains(&format!("{END} {s}")), "{}", sent(folder));
            // From the bottom, where Steam's is. The button on the right isn't for that one.
            let shown = w.shown().unwrap();
            assert!(!shown.admin && shown.said.as_ref().is_some_and(|x| x.2 == "admin"));
            w.act("admin", shown.press(None));
            assert!(heard.try_recv().is_err() && w.troubles.len() == 1);
            w.act("said-admin", shown.press(None));
            answer(heard);
            assert!(sent(folder).contains(&format!("{END} {s}")), "{}", sent(folder));
            // A window that asks him something, the same way.
            std::fs::remove_file(folder.join("refuse.txt")).unwrap();
            let asks = |d: &Detail| Did::Asks(Asked { app: d.app.clone(), keys: d.keys.clone(), again: None });
            w.heard(asks(&firefox));
            let press = w.shown().unwrap().press(Some(firefox.clone()));
            w.heard(asks(&steam));
            w.act("show", press);
            assert!(w.asks.len() == 2 && sent(folder).contains(&format!("pc show {}", act::as_words(&firefox.keys).replace(',', " "))) && !sent(folder).contains(&format!("pc show {s}")), "{}", sent(folder));
            choose(w, "Steam", None);
            let press = w.shown().unwrap().press(Some(steam.clone()));
            w.act("show", press);
            assert!(sent(folder).contains(&format!("pc show {s}")), "{}", sent(folder));
            // And opening one again.
            let ended = |d: &Detail| Did::Ended { text: format!("{} ended", d.app), id: d.id.clone(), again: Some(Again::Program(format!("C:\\Sample\\{}.exe", d.app))) };
            w.heard(ended(&firefox));
            let press = w.shown().unwrap().press(None);
            w.heard(ended(&steam));
            w.act("again", press);
            assert!(heard.try_recv().is_err() && w.said.as_ref().is_some_and(|n| n.again == Some(Again::Program("C:\\Sample\\Steam.exe".into()))), "Steam can still be opened again");
        });
    }

    #[test]
    fn what_did_not_open_again_is_said_until_he_closes_it() {
        on_stand_ins(|w, heard, folder| {
            let d = choose(w, "Firefox", None);
            let again = Again::Program("C:\\Sample\\firefox.exe".into());
            std::fs::write(folder.join("refuse.txt"), "open Windows can't find that\n").unwrap();
            w.heard(close(&d, Some(again), true).unwrap());
            let says = "Firefox closed and didn't open again. Windows can't find that";
            let said = |w: &mut Work| w.shown().unwrap().said.map(|s| (s.0, s.1, s.2));
            assert_eq!(said(w), Some((says.into(), true, "again")));
            // The next reading, and whatever else he does, leave it there.
            w.look();
            w.heard(Did::Said { text: "Steam ended".into(), bad: false });
            assert_eq!(said(w).unwrap().0, "Steam ended");
            let seen = w.shown().unwrap().said_id;
            w.dismissed(seen);
            assert_eq!(said(w).unwrap().0, says);
            // Trying again and failing says so again, and it can still be tried.
            let press = w.shown().unwrap().press(None);
            w.act("again", press);
            w.heard(answer(heard));
            assert_eq!(said(w).unwrap().2, "again");
            let seen = w.shown().unwrap().said_id;
            w.dismissed(seen);
            assert_eq!(said(w), None);
            // Opening clears it too.
            w.heard(close(&d, Some(Again::Program("C:\\Sample\\firefox.exe".into())), true).unwrap());
            std::fs::remove_file(folder.join("refuse.txt")).unwrap();
            let press = w.shown().unwrap().press(None);
            w.act("again", press);
            w.heard(answer(heard));
            assert_eq!(said(w), None);
        });
    }

    #[test]
    fn a_message_goes_by_itself_unless_something_failed() {
        on_stand_ins(|w, _, _| {
            let id = choose(w, "Firefox", None).id;
            let steam = choose(w, "Steam", None);
            let start = Instant::now();
            let say = |w: &mut Work, text: &str, bad| w.heard(Did::Said { text: text.into(), bad });
            let there = |w: &Work| w.said.as_ref().map(|n| n.text.clone());
            let second = Duration::from_secs(1);
            say(w, "Firefox closed", false);
            w.fade(start);
            w.fade(start + second * 5);
            assert_eq!(there(w).as_deref(), Some("Firefox closed"));
            // The same words again are a new message, with its own six seconds.
            let first = w.said.as_ref().unwrap().id;
            say(w, "Firefox closed", false);
            w.fade(start + second * 5);
            w.fade(start + second * 10);
            w.dismissed(first);
            assert_eq!(there(w).as_deref(), Some("Firefox closed"));
            w.fade(start + second * 11);
            assert_eq!(there(w), None);
            // Picking the app he's on keeps it, and picking another doesn't.
            w.pick(steam.id.clone());
            say(w, "Steam closed", false);
            w.pick(steam.id.clone());
            assert!(there(w).is_some());
            w.pick(id);
            assert_eq!(there(w), None);
            // A failure outlasts all of that, and whatever comes after it.
            say(w, "Access is denied", true);
            w.stuck(Trouble::new(&steam, "Steam is still running".into(), "Access is denied."));
            w.fade(start + second * 1000);
            w.pick(steam.id.clone());
            say(w, "Firefox closed", false);
            assert_eq!((w.failures.len(), w.troubles.len()), (1, 1));
            let (failure, trouble) = (w.failures[0].id, w.troubles[0].note);
            w.dismissed(trouble);
            assert_eq!((w.failures.len(), w.troubles.len()), (1, 0));
            w.dismissed(failure);
            assert!(w.failures.is_empty() && there(w).is_some());
        });
    }

    #[test]
    fn a_slow_close_only_speaks_for_its_own_app() {
        on_stand_ins(|w, heard, folder| {
            let steam = choose(w, "Steam", None);
            let firefox = choose(w, "Firefox", None);
            let program = |name: &str| Again::Program(format!("C:\\Sample\\{name}.exe"));
            // Firefox is asked to close and takes its time. Steam is asked too, and then it won't end.
            let gone = Key { id: u32::MAX, ..firefox.keys[0] };
            w.heard(Did::Asks(Asked { app: "Firefox".into(), keys: vec![gone], again: Some(program("firefox")) }));
            w.heard(Did::Asks(Asked { app: "Steam".into(), keys: steam.keys.clone(), again: Some(program("steam")) }));
            std::fs::write(folder.join("refuse.txt"), format!("admin {}\n", act::as_words(&steam.keys[..1]))).unwrap();
            w.heard(end(&steam, None).unwrap());
            std::fs::remove_file(folder.join("refuse.txt")).unwrap();
            // Firefox has closed by the next reading. Steam's failure and its open window are still there.
            w.look();
            assert!(w.asks.len() == 1 && w.asks[0].app == "Steam" && w.troubles.len() == 1);
            let shown = w.shown().unwrap();
            assert_eq!(shown.said.as_ref().map(|s| (s.0.as_str(), s.1, s.2)), Some(("Firefox closed", false, "again")));
            assert!(w.said.as_ref().is_some_and(|n| n.again == Some(program("firefox"))));
            w.act("again", shown.press(None));
            assert!(matches!(answer(heard), Did::Opened(what) if what == program("firefox")));
            assert!(w.shown().unwrap().said.is_some_and(|s| s.1 && s.0.contains("Steam is still running")));
        });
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
