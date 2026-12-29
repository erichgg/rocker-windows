//! What the agents are working on: which chat a program belongs to, and what's running or waiting for it.
//!
//! Another tool on this PC knows that and prints it (the format is "The jobs format", version 1, in its own README). Its
//! command is in settings.json as `jobs_command`, and without one the page is just as it was. It's only asked while the page
//! is open. The names of chats are private, so they're shown and never written down.

use std::collections::{BTreeMap, HashSet};

use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::Key;

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Jobs {
    version: u32,
    #[serde(default, deserialize_with = "sample_time")]
    pub at: Option<u64>,
    #[serde(default)]
    pub pc: Load,
    pub line: Option<String>,
    /// What an older queue calls its reservations. Only read when `reservations` isn't there.
    pub quiet: Option<Vec<Quiet>>,
    #[serde(default)]
    pub reservations: Told<Reservation>,
    #[serde(default, deserialize_with = "loose")]
    pub last_reservation: Option<LastReservation>,
    /// What T3 Code will start by itself. Nothing is reserved for these.
    #[serde(default)]
    pub starts: Told<Start>,
    pub jobs: Vec<Job>,
    #[serde(skip)]
    pub unknown_states: usize,
    #[serde(default)]
    pub chats: Vec<Chat>,
    #[serde(default)]
    pub small_helpers: Option<SmallHelpers>,
}

/// A list only a newer queue sends. Not sent, can't be read, and nothing in it are three answers, and the page says each.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Told<T> {
    #[default]
    NotSent,
    Unreadable,
    Rows {
        rows: Vec<T>,
        /// How many more there are that make no sense.
        damaged: usize,
    },
}

impl<T> Told<T> {
    pub fn sent(&self) -> bool {
        !matches!(self, Told::NotSent)
    }

    pub fn rows(&self) -> &[T] {
        if let Told::Rows { rows, .. } = self { rows } else { &[] }
    }
}

// Decision: One bad reservation must not hide the jobs, so nothing in here fails the whole report.
impl<'de, T: DeserializeOwned + Sentence> Deserialize<'de> for Told<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let serde_json::Value::Array(all) = serde_json::Value::deserialize(d)? else { return Ok(Told::Unreadable) };
        let count = all.len();
        let rows: Vec<T> = all.into_iter().filter_map(|row| serde_json::from_value(row).ok()).filter(|row: &T| row.text().is_some()).collect();
        let damaged = count - rows.len();
        Ok(if rows.is_empty() && damaged > 0 { Told::Unreadable } else { Told::Rows { rows, damaged } })
    }
}

/// The queue's own finished sentence. A row without one can't be shown.
pub trait Sentence {
    fn text(&self) -> Option<&str>;
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Reservation {
    #[serde(deserialize_with = "loose")]
    pub title: Option<String>,
    #[serde(deserialize_with = "loose")]
    pub text: Option<String>,
    #[serde(rename = "for", deserialize_with = "loose")]
    pub reason: Option<String>,
    #[serde(deserialize_with = "loose")]
    pub whole_pc: Option<bool>,
    #[serde(deserialize_with = "loose")]
    pub cores: Option<f64>,
    #[serde(deserialize_with = "loose")]
    pub ram_gb: Option<f64>,
    #[serde(deserialize_with = "loose")]
    pub vram_gb: Option<f64>,
    #[serde(deserialize_with = "loose")]
    pub start: Option<f64>,
    #[serde(deserialize_with = "loose")]
    pub end: Option<f64>,
    /// "set" until its time comes, "waiting" while its program isn't running, and "in_use".
    #[serde(deserialize_with = "loose")]
    pub state: Option<String>,
    #[serde(deserialize_with = "loose")]
    pub chat_info: Option<Chat>,
    #[serde(deserialize_with = "loose")]
    pub lead: Option<Chat>,
    #[serde(deserialize_with = "loose")]
    pub project: Option<String>,
    #[serde(deserialize_with = "loose")]
    pub machine: Option<String>,
}

impl Sentence for Reservation {
    fn text(&self) -> Option<&str> {
        known(&self.text)
    }
}

impl Reservation {
    pub fn purpose(&self) -> Option<&str> {
        known(&self.reason)
    }

    pub fn chat_title(&self) -> Option<&str> {
        known(&self.chat_info.as_ref()?.title)
    }

    pub fn lead_title(&self) -> Option<&str> {
        distinct_lead(self.lead.as_ref()?, self.chat_info.as_ref())
    }

    pub fn project(&self) -> Option<&str> {
        known(&self.project)
    }

    pub fn starts(&self) -> Option<u64> {
        moment(self.start)
    }

    pub fn ends(&self) -> Option<u64> {
        moment(self.end)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LastReservation {
    #[serde(deserialize_with = "loose")]
    pub text: Option<String>,
    #[serde(deserialize_with = "loose")]
    pub ended: Option<f64>,
}

impl LastReservation {
    pub fn text(&self) -> Option<&str> {
        known(&self.text)
    }

    pub fn ended(&self) -> Option<u64> {
        moment(self.ended)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Start {
    #[serde(deserialize_with = "loose")]
    pub title: Option<String>,
    #[serde(deserialize_with = "loose")]
    pub text: Option<String>,
    #[serde(deserialize_with = "loose")]
    pub start: Option<f64>,
    #[serde(deserialize_with = "loose")]
    pub repeats: Option<bool>,
    /// None opens a new chat, so a chat that can't be read has to fail the row instead.
    pub chat: Option<Chat>,
    #[serde(deserialize_with = "loose")]
    pub project: Option<String>,
    #[serde(deserialize_with = "loose")]
    pub machine: Option<String>,
}

impl Sentence for Start {
    fn text(&self) -> Option<&str> {
        known(&self.text)
    }
}

impl Start {
    pub fn title(&self) -> Option<&str> {
        known(&self.title)
    }

    pub fn starts(&self) -> Option<u64> {
        moment(self.start)
    }

    pub fn from(&self) -> String {
        let project = known(&self.project);
        match &self.chat {
            Some(chat) => known(&chat.title).or(project).unwrap_or("T3 Code").into(),
            None => project.map_or_else(|| "A new chat".into(), |p| format!("A new chat in {p}")),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Quiet {
    pub owner: Option<String>,
    pub reason: Option<String>,
    pub why: Option<String>,
    pub project: Option<String>,
    pub chat_info: Option<Chat>,
    pub lead: Option<Chat>,
    pub chat: Option<String>,
    pub start: Option<f64>,
    pub end: Option<f64>,
}

impl Quiet {
    pub fn booked_by(&self) -> Option<&str> {
        self.chat_info.as_ref().and_then(|c| known(&c.title)).or_else(|| known(&self.owner))
    }

    pub fn purpose(&self) -> Option<&str> {
        known(&self.why).or_else(|| known(&self.reason))
    }

    pub fn lead_title(&self) -> Option<&str> {
        distinct_lead(self.lead.as_ref()?, self.chat_info.as_ref())
    }

    pub fn upcoming(&self, now: f64) -> Option<(f64, f64)> {
        self.times().filter(|(_, end)| *end > now)
    }

    /// None when it doesn't say, or says something that can't be.
    pub fn times(&self) -> Option<(f64, f64)> {
        let (start, end) = (self.start?, self.end?);
        // Stay inside the range of Windows FILETIME before converting to local time.
        (start >= 0.0 && start < end && end < 253_402_300_800.0).then_some((start, end))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Load {
    pub ram_total_gb: Option<f64>,
    pub ram_free_gb: Option<f64>,
    pub cores_busy: Option<f64>,
    pub cores_total: Option<u32>,
    pub cpu_pct: Option<f64>,
    pub gpu_util_pct: Option<f64>,
    pub gpu_temp_c: Option<f64>,
    pub vram_used_gb: Option<f64>,
    pub vram_total_gb: Option<f64>,
    pub profile: Option<String>,
    pub keep_free_cpu_threads: Option<f64>,
    pub keep_free_ram_gb: Option<f64>,
    pub keep_free_vram_gb: Option<f64>,
    pub coming_ram_gb: Option<f64>,
    pub coming_vram_gb: Option<f64>,
    pub starting_cpu_threads: Option<f64>,
    pub slots: Option<BTreeMap<String, u32>>,
    pub slot_reasons: Option<BTreeMap<String, String>>,
    pub model_server: Option<ModelServer>,
}

impl Load {
    pub fn memory(&self) -> Option<(f64, f64)> {
        let (total, free) = (self.ram_total_gb?, self.ram_free_gb?);
        (total > 0.0 && free >= 0.0 && free <= total).then_some((total - free, total))
    }

    pub fn busy_cores(&self) -> Option<(f64, u32)> {
        let (busy, total) = (self.cores_busy?, self.cores_total?);
        (total > 0 && busy.is_finite() && busy >= 0.0).then_some((busy, total))
    }

    pub fn vram(&self) -> Option<(f64, f64)> {
        let (used, total) = (self.vram_used_gb?, self.vram_total_gb?);
        (total > 0.0 && (0.0..=total).contains(&used)).then_some((used, total))
    }

    pub fn cpu_utilization(&self) -> Option<f64> {
        self.cpu_pct.filter(|n| (0.0..=100.0).contains(n))
    }

    pub fn gpu_utilization(&self) -> Option<f64> {
        self.gpu_util_pct.filter(|n| (0.0..=100.0).contains(n))
    }

    pub fn cpu_after_starts(&self) -> Option<f64> {
        let total = f64::from(self.cores_total.filter(|n| *n > 0)?);
        let starting = self.starting_cpu_threads.filter(|n| *n >= 0.0)?;
        // Decision: Match the queue gate's system measurement and starting reservations.
        Some(total * (1.0 - self.cpu_utilization()? / 100.0) - starting)
    }

    pub fn vram_after_bookings(&self) -> Option<f64> {
        let (used, total) = self.vram()?;
        let coming = self.coming_vram_gb.filter(|n| *n >= 0.0)?;
        Some(total - used - coming)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ModelServer {
    pub processes: Option<u32>,
    pub cores: Option<f64>,
    pub ram_gb: Option<f64>,
    pub vram_gb: Option<f64>,
}

/// Anything the tool doesn't know is null there and None here, and the page leaves it out.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Job {
    /// The process number and start time, or a place in the line while it waits.
    pub id: String,
    pub state: Option<String>,
    pub paused: Option<bool>,
    #[serde(deserialize_with = "loose")]
    pub front: Option<bool>,
    #[serde(deserialize_with = "loose")]
    pub background: Option<bool>,
    pub name: Option<String>,
    #[serde(deserialize_with = "reported_why")]
    pub why: Option<String>,
    pub class: Option<String>,
    pub pid: Option<u32>,
    pub started: Option<u64>,
    #[serde(deserialize_with = "creation_time")]
    pub born_100ns: Option<i64>,
    pub usual_s: Option<f64>,
    pub project: Option<String>,
    pub chat: Option<Chat>,
    pub lead: Option<Chat>,
    pub asked: Option<bool>,
    /// "chat" asked for its room, or "queue" when it never did and the queue set some aside by itself.
    pub booked_by: Option<String>,
    pub booking_id: Option<String>,
    pub reserved_since: Option<f64>,
    pub expected_end: Option<f64>,
    pub reserved_ram_gb: Option<f64>,
    pub reserved_commit_gb: Option<f64>,
    pub reserved_vram_gb: Option<f64>,
    pub reserved_cpu_threads: Option<f64>,
    pub bookings: Option<Vec<Booking>>,
    pub seconds: Option<f64>,
    pub ram_gb: Option<f64>,
    pub commit_gb: Option<f64>,
    pub asked_gb: Option<f64>,
    pub cores: Option<f64>,
    pub vram_gb: Option<f64>,
    pub asked_vram_gb: Option<f64>,
    pub over_gb: Option<f64>,
    pub place: Option<u32>,
    pub waiting_for: Option<String>,
    #[serde(deserialize_with = "loose")]
    pub machine: Option<String>,
}

/// The programs too small for a row of their own, as the queue says it: "13 small helpers, 0.2 GB".
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SmallHelpers {
    pub text: Option<String>,
}

/// One thing the queue set aside. A job that starts others can hold several, and two rows can share one.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Booking {
    pub booking_id: Option<String>,
    pub reserved_ram_gb: Option<f64>,
    pub reserved_vram_gb: Option<f64>,
    pub reserved_cpu_threads: Option<f64>,
}

/// All that running jobs have reserved. None is something the queue doesn't report, which isn't the same as nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Reserved {
    pub ram_gb: Option<f64>,
    pub vram_gb: Option<f64>,
    pub cores: Option<f64>,
}

// Some providers sample between seconds. Only this display timestamp may
// be rounded down. Process creation times still require an exact integer.
fn sample_time<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    Option::<f64>::deserialize(d)?.map(|t| {
        if (0.0..253_402_300_800.0).contains(&t) {
            Ok(t as u64)
        } else {
            Err(serde::de::Error::custom("invalid queue timestamp"))
        }
    }).transpose()
}

/// Whatever isn't what it should be is unknown, and the rest of the row still counts.
fn loose<'de, T: DeserializeOwned, D: serde::Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).ok())
}

/// A time that Windows can turn into a local one.
fn moment(seconds: Option<f64>) -> Option<u64> {
    seconds.filter(|s| *s > 0.0 && *s < 253_402_300_800.0).map(|s| s as u64)
}

/// A present but null reason is a missing answer. A whole queue with no
/// such field is an older provider and shouldn't get a Why row at all.
fn reported_why<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Some(Option::<String>::deserialize(d)?.unwrap_or_default()))
}

/// Some queue tools quote FILETIME because a floating point number would lose
/// the last digits. An unreadable time must never enable Stop.
fn creation_time<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(value.as_i64().or_else(|| value.as_str()?.parse().ok()).filter(|n| *n > 0))
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Chat {
    pub id: Option<String>,
    pub title: Option<String>,
    pub project: Option<String>,
    pub agents: Option<Vec<String>>,
}

/// What to call one process and everything it started.
#[derive(Debug, Clone, PartialEq)]
pub struct Label {
    /// Its number, and the second it started, counted from 1970.
    pub process: (u32, i64),
    pub born_100ns: Option<i64>,
    pub name: String,
    /// The chat and the project.
    pub note: String,
    /// The job it is. None is a chat.
    pub job: Option<String>,
}

impl Label {
    pub fn is(&self, key: Key) -> bool {
        self.process == (key.id, seconds(key.born)) && self.born_100ns.is_none_or(|born| born == key.born)
    }
}

/// Windows counts tenths of a microsecond since 1601.
pub fn seconds(born: i64) -> i64 {
    born / 10_000_000 - 11_644_473_600
}

fn process(id: &str) -> Option<(u32, i64)> {
    let (id, start) = id.split_once('-')?;
    Some((id.parse().ok()?, start.parse().ok()?))
}

fn known(text: &Option<String>) -> Option<&str> {
    text.as_deref().map(str::trim).filter(|t| !t.is_empty() && *t != "unknown")
}

fn distinct_lead<'a>(lead: &'a Chat, chat: Option<&Chat>) -> Option<&'a str> {
    let title = known(&lead.title)?;
    if let Some(chat) = chat {
        let same = match (known(&lead.id), known(&chat.id)) {
            (Some(a), Some(b)) => a == b,
            _ => known(&chat.title) == Some(title),
        };
        if same {
            return None;
        }
    }
    Some(title)
}

pub fn work_name(class: &str) -> &str {
    match class {
        "compile" => "Build",
        "check" => "Code check",
        "codegen" => "Writing code",
        "repo-inspect" => "Reading code",
        "local-inference" => "Local model",
        "gpu-3d" => "3D graphics",
        "editor-run" => "Game in the editor",
        "play-undrawn" => "Game without graphics",
        "play" | "gaming" => "Game",
        "browser" => "Browser",
        "ocr" => "Reading text in images",
        "research" => "Research",
        "blender" => "Blender",
        _ => class,
    }
}

/// The queue can give us a script name instead of a description. Only tidy
/// the filename. A program name alone says nothing about the work it does.
fn script_label(name: &str) -> Option<String> {
    let (program, file) = name.split_once(' ').unwrap_or(("", name));
    let (stem, ext) = file.rsplit_once('.')?;
    let interpreter = match ext.to_ascii_lowercase().as_str() {
        "py" | "pyw" => matches!(program, "py" | "python" | "python3" | "pythonw"),
        "js" | "cjs" | "mjs" | "ts" => program == "node",
        "ps1" => matches!(program, "pwsh" | "powershell"),
        "sh" => matches!(program, "sh" | "bash"),
        _ => return None,
    };
    if !interpreter && !program.is_empty()
        || !stem.chars().all(|c| c.is_alphanumeric() || "._- ()".contains(c)) {
        return None;
    }
    let label = stem.replace(['-', '_'], " ").split_whitespace().collect::<Vec<_>>().join(" ");
    (!label.is_empty()).then_some(label)
}

impl Job {
    pub fn selection(&self) -> String {
        match self.verified_root() {
            Some(key) => format!("{}@{}", self.id, key.born),
            None => self.id.clone(),
        }
    }

    /// A second is enough for a legacy label, never for an action.
    pub fn verified_root(&self) -> Option<Key> {
        let (id, second) = process(&self.id)?;
        let born = self.born_100ns?;
        (self.runs() && id > 0 && self.pid.is_none_or(|pid| pid == id)
            && seconds(born) == second && self.started.is_none_or(|start| start == second as u64))
            .then_some(Key { id, born })
    }

    pub fn runs(&self) -> bool {
        self.state.as_deref() == Some("running")
    }

    pub fn waits(&self) -> bool {
        self.state.as_deref() == Some("waiting")
    }

    /// A program with nothing reserved that's too small to matter: under a quarter of a GB and half a core.
    pub fn is_small_helper(&self) -> bool {
        self.runs() && !self.paused() && self.asked == Some(false) && self.reserved_ram_gb.is_none()
            && self.ram_gb.is_none_or(|gb| gb < 0.25) && self.cores.is_none_or(|n| n < 0.5)
    }

    pub fn paused(&self) -> bool {
        self.runs() && self.paused == Some(true)
    }

    // Decision: the flags say which priority was requested. Age and available space
    // can change the order, so neither flag tells us who actually went first.
    pub fn priority(&self) -> &'static str {
        match (self.front, self.background) {
            (_, Some(true)) => "Background",
            (Some(true), _) => "Asked to go first",
            _ => "",
        }
    }

    pub fn position(&self) -> Option<u32> {
        self.place.filter(|p| self.waits() && *p > 0)
    }

    pub fn memory_detail(&self) -> String {
        if !self.runs() {
            return String::new();
        }
        [(self.ram_gb, "in use"), (self.commit_gb, "set aside by Windows")].into_iter().filter_map(|(value, label)| {
            let n = value.filter(|n| n.is_finite() && *n >= 0.0)?;
            Some(format!("{n:.2} GB {label}"))
        }).collect::<Vec<_>>().join(", ")
    }

    pub fn name(&self) -> &str {
        known(&self.name).unwrap_or("Unnamed job")
    }

    pub fn description(&self) -> String {
        let name = self.name();
        if let Some(label) = script_label(name) {
            return label;
        }
        let plain = match name {
            "cargo test" => "Running tests",
            "cargo build" => "Building the app",
            "cargo check" => "Checking the code",
            "python (typed in)" => "Python command",
            "node (typed in)" => "Node command",
            _ => work_name(name),
        };
        if plain != name {
            return plain.into();
        }
        let label = if name.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_')) {
            name.replace(['-', '_'], " ")
        } else {
            name.to_string()
        };
        let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
        if let Some(class) = known(&self.class) {
            let work = work_name(class);
            if work != class && !label.to_lowercase().contains(&work.to_lowercase()) {
                return format!("{work}, {label}");
            }
        }
        label
    }

    pub fn title(&self) -> Option<&str> {
        self.chat.as_ref().and_then(|c| known(&c.title))
    }

    pub fn purpose(&self) -> &str {
        known(&self.why).unwrap_or("No reason given")
    }

    pub fn lead_title(&self) -> Option<&str> {
        distinct_lead(self.lead.as_ref()?, self.chat.as_ref())
    }

    pub fn since(&self) -> Option<u64> {
        self.reserved_since.filter(|s| self.runs() && *s > 0.0 && *s < 253_402_300_800.0)
            .map(|s| s as u64).or_else(|| self.started.filter(|s| *s > 0 && *s < 253_402_300_800))
    }

    /// The usual duration estimates a run, never the length of a wait.
    pub fn expected_end(&self) -> Option<f64> {
        self.expected_end.filter(|end| self.runs() && !self.paused() && *end > 0.0 && *end < 253_402_300_800.0)
    }

    pub fn project(&self) -> Option<&str> {
        known(&self.project).or_else(|| known(&self.chat.as_ref()?.project))
    }

    pub fn wait_reason(&self) -> Option<&str> {
        known(&self.waiting_for).filter(|_| self.waits())
    }

    pub fn booking(&self) -> Option<&str> {
        known(&self.booking_id).filter(|_| self.runs())
    }

    pub fn plain_wait(&self) -> String {
        if !self.waits() {
            return String::new();
        }
        let Some(why) = self.wait_reason() else { return "The queue didn't give a reason.".into() };
        // The reservation's own sentence, and then what's short beside it. It's the same sentence as in the reservations.
        if why.starts_with("Reserved for ") {
            return match why.split_once(". This doesn't fit in what's left: ") {
                Some((reserved, short)) => {
                    let rest = Job { waiting_for: Some(short.into()), ..self.clone() };
                    format!("{reserved}. {}", rest.plain_wait())
                }
                None => format!("{}.", why.trim_end_matches('.')),
            };
        }
        if let Some(rest) = why.strip_prefix("VRAM: ") {
            // This is what the gate still had free after other reservations.
            // Subtracting the card counters here can overstate that amount.
            if let Some((free, _)) = rest.split_once(" GB free")
                && let Some((_, request)) = rest.split_once(", 1 x ")
                && let Some((needed, detail)) = request.split_once(" GB reservation leaves ")
            {
                let mut reason = format!("It needs {needed} GB of graphics memory and {free} GB is free.");
                if let Some((_, reserve)) = detail.split_once(" keeps ") {
                    reason.push_str(&format!(" The queue keeps {reserve}."));
                }
                return reason;
            }
            if let Some((_, amount)) = rest.split_once(" needs ") {
                return format!("It needs {} of graphics memory.", amount.trim_end_matches('.'));
            }
            return "There isn't enough free graphics memory.".into();
        }
        if let Some(rest) = why.strip_prefix("RAM: ") {
            if rest.starts_with("It needs ") {
                return rest.into();
            }
            // Keep the exact figures, including any extra precision needed to
            // explain a small shortfall. Never infer a wait from free RAM alone.
            if let Some((free, needed)) = rest.split_once(" GB available; this job requests ") {
                return format!("It needs {needed} of memory and only {free} GB is free.");
            }
            if let Some((free, detail)) = rest.split_once(" GB available, ")
                && let Some((starting, detail)) = detail.split_once(" GB for agents starting, ")
                && let Some((needed, reserve)) = detail.split_once(" GB requested, ")
                && let Some(reserve) = reserve.strip_suffix(" GB kept free")
            {
                return format!("It needs {needed} GB of memory. Of the {free} GB free, new agents need {starting} GB and the PC keeps {reserve} GB free.");
            }
            if let Some((free, detail)) = rest.split_once(" GB available and ")
                && let Some((coming, request)) = detail.split_once(" GB still coming to jobs just admitted, so 1 x ")
                && let Some((need, rest)) = request.split_once(" GB would leave ")
                && let Some((_, floor)) = rest.split_once(" GB, under the ")
                && let Some(floor) = floor.strip_suffix(" GB floor")
            {
                let rounded = |text: &str| text.parse::<f64>().map_or_else(|_| text.to_string(), |n| format!("{n:.2}"));
                return format!("It needs {need} GB of memory. Of the {free} GB free, jobs starting now need about {} GB and the PC keeps {floor} GB free.", rounded(coming));
            }
            if let Some((free, detail)) = rest.split_once(" GB available, 1 x ")
                && let Some((need, rest)) = detail.split_once(" GB reservation leaves ")
                && let Some((left, profile)) = rest.split_once(" GB, profile ")
                && let Some((_, reserve)) = profile.split_once(" keeps ")
            {
                if left.starts_with('-') {
                    return format!("It needs {need} GB of memory and only {free} GB is free.");
                }
                return format!("It needs {need} GB of memory. That would leave {left} GB of the {free} GB available, but the queue keeps {reserve}.");
            }
        }
        let (kind, detail) = why.split_once(':').unwrap_or((why, ""));
        let detail = detail.trim();
        match kind {
            "RAM" => "There isn't enough free memory.",
            "commit" | "commit charge" if detail.contains("only ") => "Windows has already set aside too much memory to start this job.",
            "commit" | "commit charge" => "Windows would have to set aside more memory than the queue allows.",
            "CPU" if detail.starts_with("no reading") => "The queue can't tell how busy the processor is.",
            "CPU" if detail.contains("busy") => "The processor is too busy.",
            "CPU" | "CPU threads" => "The queue needs to keep some of the processor free for you.",
            "GPU" if detail.starts_with("no readings") => "The queue can't check the graphics card.",
            "GPU" => "The graphics card is too busy.",
            "GPU temperature" => "The graphics card needs to cool down.",
            "line" if detail.contains("spacing starts") => "The queue is spacing out the starts after a reservation.",
            "line" if detail.contains("retrying after") => "The queue is checking again now that a reservation has ended.",
            "line" if detail.contains("first retry") => "An earlier job gets the first turn after a reservation.",
            "line" => "An earlier job needs the available space first.",
            "starting" => "The queue is already running or starting as many jobs of this kind as it allows.",
            "cap" => "This request is for more jobs than the queue allows at once.",
            "already running" => "Another program needs to close first.",
            "disk" => "There isn't enough free space on the drive.",
            "background" if detail.contains("graphics card") => "Another job is using the graphics card.",
            "background" if detail.contains("rendering or recording") => "Another program may be rendering or recording.",
            "background" => "These background jobs run one at a time.",
            "quiet" | "reserved" => "The PC is reserved for someone else.",
            _ => "The queue gave another reason. See Queue details.",
        }.into()
    }

    pub fn waiting_on(&self) -> Option<&'static str> {
        let why = self.wait_reason()?;
        if why.starts_with("Reserved for ") {
            return Some("a reservation to end");
        }
        Some(match why.split(':').next()? {
            "RAM" | "commit" | "commit charge" => "more memory",
            "VRAM" => "graphics memory",
            "GPU" | "GPU temperature" => "the graphics card",
            "CPU" | "CPU threads" => "the processor",
            "disk" => "disk space",
            "already running" => "another program to close",
            "line" => "an earlier job",
            "quiet" | "reserved" => "a reservation to end",
            "starting" | "background" => "a turn",
            _ => return None,
        })
    }

    /// The memory it needs, and what's free for jobs once the queue has kept its own share back. Both in GB. It's the
    /// graphics card's when `waiting_on` says so.
    pub fn short_of(&self) -> Option<(f64, f64)> {
        self.memory_wait().map(|(need, free, floor)| (need, (free - floor).max(0.0)))
    }

    /// Requested, available after new starts, and kept free. The gap can be
    /// larger than the request when even the queue's minimum isn't free.
    pub fn memory_wait(&self) -> Option<(f64, f64, f64)> {
        let why = self.wait_reason()?;
        let (_, rest) = why.strip_prefix("RAM: ").or_else(|| why.strip_prefix("VRAM: "))?.split_once("1 x ")?;
        let (need, rest) = rest.split_once(" GB ")?;
        let (left, kept) = if let Some(rest) = rest.strip_prefix("reservation leaves ") {
            let (left, rest) = rest.split_once(" GB")?;
            (left, rest.split_once(" keeps ")?.1)
        } else {
            let (left, rest) = rest.strip_prefix("would leave ")?.split_once(" GB")?;
            (left, rest.split_once("under the ")?.1)
        };
        let number = |text: &str| text.trim().parse::<f64>().ok().filter(|n| n.is_finite());
        let (need, left, kept) = (number(need)?, number(left)?, number(kept.split_once(" GB")?.0)?);
        let free = need + left;
        (need > 0.0 && kept >= 0.0 && left < kept).then_some((need, free, kept))
    }

    pub fn age(&self) -> Option<String> {
        self.seconds.filter(|s| *s >= 0.0).map(|s| how_long(s as i64))
    }

    pub fn usual(&self) -> Option<String> {
        self.usual_s.filter(|s| *s > 0.0).map(|s| how_long(s.ceil() as i64))
    }

    pub fn timing(&self) -> String {
        let duration = self.age();
        if self.waits() {
            let place = match self.position() {
                Some(1) => "First in line".into(),
                Some(2) => "Second in line".into(),
                Some(3) => "Third in line".into(),
                Some(n) => format!("#{n} in line"),
                None => "Waiting".into(),
            };
            return match (self.position(), duration) {
                (Some(_), Some(age)) => format!("{place}, waiting {age}"),
                (None, Some(age)) => format!("Waiting {age}"),
                _ => place,
            };
        }
        let state = if self.paused() { "Paused" } else { "Running" };
        match duration {
            None => state.into(),
            Some(age) if self.paused() => format!("Paused, started {age} ago"),
            Some(age) => format!("Running for {age}"),
        }
    }

    pub fn machine(&self) -> Option<&str> {
        known(&self.machine)
    }

    /// The chat title and project, or whichever one is known.
    pub fn whose(&self) -> String {
        [self.title(), self.project().filter(|p| Some(*p) != self.title())].into_iter().flatten().collect::<Vec<_>>().join(", ")
    }
}

impl Jobs {
    pub fn ordered(&self) -> Vec<&Job> {
        let mut jobs: Vec<_> = self.jobs.iter().filter(|j| j.runs() || j.waits()).collect();
        // Preserve the source order among running jobs and among ties.
        jobs.sort_by_key(|j| (j.waits(), j.paused(), j.position().unwrap_or(u32::MAX)));
        jobs
    }

    /// What's in use first, then what holds nobody up, then what's coming.
    pub fn reservations_in_order(&self) -> Vec<&Reservation> {
        let mut all: Vec<_> = self.reservations.rows().iter().collect();
        all.sort_by_key(|r| {
            let state = match r.state.as_deref() { Some("in_use") => 0, Some("waiting") => 1, _ => 2 };
            (state, r.starts().unwrap_or(u64::MAX))
        });
        all
    }

    pub fn reserved(&self) -> Reserved {
        let mut all = Reserved::default();
        let mut seen = HashSet::new();
        let mut add = |ram: Option<f64>, vram: Option<f64>, cores: Option<f64>| {
            for (sum, value) in [(&mut all.ram_gb, ram), (&mut all.vram_gb, vram), (&mut all.cores, cores)] {
                if let Some(n) = value.filter(|n| n.is_finite() && *n >= 0.0) { *sum = Some(sum.unwrap_or(0.0) + n); }
            }
        };
        for job in self.jobs.iter().filter(|j| j.runs()) {
            let held = job.bookings.as_deref().unwrap_or_default();
            for b in held {
                if known(&b.booking_id).is_none_or(|id| seen.insert(id)) {
                    add(b.reserved_ram_gb, b.reserved_vram_gb, b.reserved_cpu_threads);
                }
            }
            if held.is_empty() && job.booking().is_none_or(|id| seen.insert(id)) {
                add(job.reserved_ram_gb, job.reserved_vram_gb, job.reserved_cpu_threads);
            }
        }
        all
    }

    /// Whether the report covers more than one PC. Naming the only one there is would say nothing.
    pub fn several_machines(&self) -> bool {
        let all = self.jobs.iter().map(|j| &j.machine).chain(self.reservations.rows().iter().map(|r| &r.machine))
            .chain(self.starts.rows().iter().map(|s| &s.machine));
        all.filter_map(known).collect::<HashSet<_>>().len() > 1
    }

    pub fn unsupported_version(text: &str) -> bool {
        #[derive(Deserialize)]
        struct Format { version: u32 }
        serde_json::from_str::<Format>(text).is_ok_and(|v| v.version != 1)
    }

    pub fn read(text: &str) -> Option<Jobs> {
        let mut report = serde_json::from_str::<Jobs>(text).ok().filter(|j| j.version == 1)?;
        // Only an explicit list can clear a previous reading. A partial row or
        // ambiguous identity could otherwise hide work or select two jobs.
        report.jobs.retain(|j| !matches!(j.state.as_deref(), Some("finished" | "failed" | "killed" | "cancelled" | "orphaned")));
        let count = report.jobs.len();
        report.jobs.retain(|j| j.runs() || j.waits() || j.state.as_deref().is_none_or(|s| s.trim().is_empty()));
        report.unknown_states = count - report.jobs.len();
        let mut ids = HashSet::new();
        let mut selections = HashSet::new();
        for j in &mut report.jobs {
            if !(j.runs() || j.waits()) || j.id.trim().is_empty() || !ids.insert(&j.id) || !selections.insert(j.selection()) {
                return None;
            }
            if j.seconds.is_none() {
                j.seconds = report.at.and_then(|at| at.checked_sub(j.started?)).map(|s| s as f64);
            }
        }
        Some(report)
    }

    pub fn has_snapshot(&self) -> bool {
        self.version == 1
    }

    /// The local helper samples on request. Keep older v1 providers without a
    /// timestamp compatible, but never use a replay to replace newer readings.
    pub fn accepts(&self, next: &Jobs, now: u64, max_age: u64) -> bool {
        match next.at {
            Some(at) => now.checked_sub(at).is_some_and(|age| age <= max_age)
                && self.at.is_none_or(|old| at >= old),
            None => self.at.is_none(),
        }
    }

    pub fn labels(&self) -> Vec<Label> {
        let chats = self.chats.iter().flat_map(|c| {
            let project = known(&c.project).unwrap_or_default().to_string();
            let name = known(&c.title).map(String::from);
            c.agents.iter().flatten().filter_map(move |id| {
                Some(Label { process: process(id)?, born_100ns: None, name: name.clone()?, note: project.clone(), job: None })
            })
        });
        let jobs = self.jobs.iter().filter(|j| j.runs()).filter_map(|j| {
            Some(Label { process: process(&j.id)?, born_100ns: j.born_100ns, name: j.name().into(), note: j.whose(), job: Some(j.id.clone()) })
        });
        chats.chain(jobs).collect()
    }

    pub fn job(&self, id: &str) -> Option<&Job> {
        self.jobs.iter().find(|j| j.id == id)
    }
}

/// 40 s, 12 min, or 3 h 5 min.
pub fn how_long(seconds: i64) -> String {
    match seconds.max(0) {
        s if s < 60 => format!("{s} s"),
        s if s < 3600 => format!("{} min", s / 60),
        s => match s % 3600 / 60 {
            0 => format!("{} h", s / 3600),
            m => format!("{} h {m} min", s / 3600),
        },
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub const SAMPLE: &str = r#"{"version": 1, "at": 1798261500, "pc": {"cores_busy": null}, "jobs": [
        {"id": "line-7", "state": "waiting", "name": "editor-run", "class": null, "asked": true, "project": "sample-catalog",
         "chat": {"id": "a", "title": "Index review", "parent_id": null}, "pid": null, "processes": 0, "ram_gb": 0.0, "cores": 0.0,
         "started": 1798261400, "seconds": 100, "asked_gb": 12.0, "place": 1, "front": false, "waiting_for": "memory is short"},
        {"id": "3-1798261488", "state": "running", "name": "cargo test", "class": null, "asked": null, "project": "unknown",
         "chat": null, "pid": 3, "processes": 5, "ram_gb": null, "vram_gb": null, "started": 1798261488, "seconds": 12,
         "asked_gb": null, "place": null, "waiting_for": null, "something_new": [1]}],
        "chats": [{"id": "a", "title": "Index review", "parent_id": null, "project": "sample-catalog", "agent_ram_gb": 0.2, "jobs": 1,
          "agents": ["2-1798250000", "nonsense"]}, {"id": "b", "title": null, "project": null, "agents": null}],
        "other_ram_gb": 9.8, "problems": []}"#;

    #[test]
    fn priority_doesnt_claim_a_job_has_overtaken_another() {
        let data = Jobs::read(r#"{"version":1,"jobs":[
            {"id":"line-1","state":"waiting","place":2,"front":true},
            {"id":"3-4","state":"running","background":true},
            {"id":"4-5","state":"running","front":false,"background":false},
            {"id":"line-2","state":"waiting","front":"bad","background":null},
            {"id":"line-3","state":"waiting"}
        ]}"#).unwrap();
        assert_eq!(data.jobs.iter().map(Job::priority).collect::<Vec<_>>(), ["Asked to go first", "Background", "", "", ""]);
        assert_eq!(data.jobs[0].position(), Some(2));
    }

    #[test]
    fn what_a_job_needs_and_what_is_free_for_it_come_from_the_queues_own_figures() {
        let mut job = Job { state: Some("waiting".into()), ..Job::default() };
        let mut said = |why: &str| {
            job.waiting_for = Some(why.into());
            job.short_of().map(|(need, room)| (format!("{need:.2}"), format!("{room:.2}")))
        };
        let pair = |a: &str, b: &str| Some((a.to_string(), b.to_string()));
        assert_eq!(said("RAM: 9.23 GB available, 1 x 8.4 GB reservation leaves 0.83 GB, profile 'swarm' keeps 3.2 GB free"), pair("8.40", "6.03"));
        assert_eq!(said("RAM: 7.8 GB available and 3.148228 GB still coming to jobs just admitted, so 1 x 3.0 GB would leave 1.651772 GB, under the 2 GB floor"),
            pair("3.00", "2.65"));
        assert_eq!(said("RAM: 1 GB available, 1 x 8 GB reservation leaves -7 GB, profile 'swarm' keeps 3.2 GB free"), pair("8.00", "0.00"));
        assert_eq!(said("VRAM: 7.99 GB free after what running jobs have booked, 1 x 8.0 GB reservation leaves -0.01 GB, profile 'swarm' keeps 0.1 GB free"), pair("8.00", "7.89"));
        for why in ["RAM: short", "CPU threads: 1 idle, 1 x 1 reservation leaves 0, profile 'swarm' keeps 2 free", "line: another asked first"] {
            assert_eq!(said(why), None, "{why}");
        }
    }

    #[test]
    fn memory_wait_keeps_the_full_shortfall_below_the_floor() {
        let why = "RAM: 0.9 GB available, 1 x 3 GB reservation leaves -2.1 GB, profile 'work' keeps 3.2 GB free";
        let job = Job { state: Some("waiting".into()), waiting_for: Some(why.into()), ..Job::default() };
        let (need, free, floor) = job.memory_wait().unwrap();
        assert_eq!(format!("{:.1}", need + floor - free), "5.3");
        assert_eq!(job.short_of(), Some((3.0, 0.0)));
    }

    #[test]
    fn what_is_not_known_is_left_out() {
        let j = Jobs::read(SAMPLE).unwrap();
        let labels = j.labels();
        assert_eq!(labels.len(), 2);
        assert_eq!((labels[0].name.as_str(), labels[0].note.as_str(), labels[0].process), ("Index review", "sample-catalog", (2, 1798250000)));
        assert_eq!((labels[1].name.as_str(), labels[1].note.as_str()), ("cargo test", ""));
        assert!(j.jobs[0].waits() && j.job("line-7").unwrap().whose() == "Index review, sample-catalog");
        // A later format, and anything that isn't one, is the same as no tool at all.
        assert!(Jobs::read(&SAMPLE.replace("\"version\": 1", "\"version\": 2")).is_none());
        assert!(Jobs::read("Traceback (most recent call last)").is_none());
    }

    #[test]
    fn stale_or_future_reports_cannot_clear_a_current_selection() {
        let old = Jobs::read(SAMPLE).unwrap();
        let now = old.at.unwrap() + 2;
        let report = |at| Jobs { version: 1, at, ..Jobs::default() };
        for at in [None, Some(1), Some(now - 3), Some(now + 1)] {
            assert!(!old.accepts(&report(at), now, 20));
        }
        assert!(old.accepts(&report(Some(now)), now, 20));
        assert!(!Jobs::default().accepts(&report(Some(1)), now, 20));
        assert!(Jobs::default().accepts(&report(None), now, 20));
    }

    #[test]
    fn a_list_that_isnt_sent_cant_be_read_or_is_empty_are_three_answers() {
        let read = |more: &str| Jobs::read(&format!(r#"{{"version":1,"jobs":[{{"id":"1-30","state":"running"}}]{more}}}"#)).unwrap();
        let old = read("");
        assert!(!old.reservations.sent() && !old.starts.sent() && old.last_reservation.is_none());
        for bad in ["null", "7", r#""soon""#, "{}", "[7]", "[{}]", r#"[{"text":""}]"#, r#"[{"text":5}]"#] {
            let jobs = read(&format!(r#","reservations":{bad},"starts":{bad},"last_reservation":{bad}"#));
            assert_eq!((&jobs.reservations, &jobs.starts), (&Told::Unreadable, &Told::Unreadable), "{bad}");
            assert!(jobs.last_reservation.is_none_or(|last| last.text().is_none()), "{bad}");
            assert_eq!(jobs.jobs.len(), 1, "a damaged list never hides the jobs: {bad}");
        }
        let empty = read(r#","reservations":[],"starts":[]"#);
        assert_eq!(empty.reservations, Told::Rows { rows: vec![], damaged: 0 });
        let some = read(r#","reservations":[{"text":"Reserved for Trestle until 23:12","cores":"eight","ram_gb":6,"start":-4,"end":1e300,"lead":7},{"text":null}],
            "starts":[{"text":"Set to start at 05:00","chat":null,"project":"Garden"},{"text":"Set to start at 06:00","chat":"a"}]"#);
        let Told::Rows { rows, damaged: 1 } = &some.reservations else { panic!("{:?}", some.reservations) };
        assert_eq!((rows[0].cores, rows[0].ram_gb, rows[0].starts(), rows[0].ends(), rows[0].lead_title()), (None, Some(6.0), None, None, None));
        let Told::Rows { rows, damaged: 1 } = &some.starts else { panic!("{:?}", some.starts) };
        assert_eq!(rows[0].from(), "A new chat in Garden", "and a chat that can't be read isn't a new one");
    }

    #[test]
    fn a_job_behind_a_reservation_gets_the_reservations_own_sentence() {
        let said = |why: &str| {
            let job = Job { state: Some("waiting".into()), waiting_for: Some(why.into()), ..Job::default() };
            (job.plain_wait(), job.waiting_on())
        };
        let whole = "Reserved for Trestle's demo until 23:12. Still finishing: Atlas and Tests";
        assert_eq!(said(whole), (format!("{whole}."), Some("a reservation to end")));
        let part = "Reserved for Trestle's demo until 23:12, with 8 cores and 6 GB of memory";
        for short in ["RAM: 6.7 GB available; this job requests 8.0 GB", "RAM: 6.7 GB available, 1 x 8.0 GB reservation leaves -1.3 GB, profile 'swarm' keeps 3.2 GB free"] {
            assert_eq!(said(&format!("{part}. This doesn't fit in what's left: {short}")).0, format!("{part}. It needs 8.0 GB of memory and only 6.7 GB is free."));
        }
    }

    #[test]
    fn a_number_used_again_is_not_the_same_process() {
        let label = &Jobs::read(SAMPLE).unwrap().labels()[0];
        let born = |s: i64| (s + 11_644_473_600) * 10_000_000 + 1234;
        assert!(label.is(Key { id: 2, born: born(1798250000) }));
        assert!(!label.is(Key { id: 2, born: born(1798250060) }) && !label.is(Key { id: 3, born: born(1798250000) }));
    }

    #[test]
    fn job_identity_requires_every_tick_of_the_creation_time() {
        let key = Key { id: 3, born: 134_427_350_880_000_123 };
        let report = |time: &str| Jobs::read(&format!(r#"{{"version":1,"jobs":[{{
            "id":"3-1798261488","state":"running","pid":3,"started":1798261488,"born_100ns":{time}
        }}]}}"#)).unwrap();
        for time in ["134427350880000123", r#""134427350880000123""#] {
            let mut jobs = report(time);
            let label = &jobs.labels()[0];
            assert!(label.is(key));
            assert!(!label.is(Key { born: key.born + 1, ..key }));
            assert!(!label.is(Key { born: key.born + 10_000_000, ..key }));
            assert_eq!(jobs.jobs[0].verified_root(), Some(key));
            jobs.jobs[0].pid = Some(4);
            assert_eq!(jobs.jobs[0].verified_root(), None);
            jobs.jobs[0].pid = Some(3);
            jobs.jobs[0].started = Some(1798261487);
            assert_eq!(jobs.jobs[0].verified_root(), None);
        }
        for bad in ["null", "0", "true", "134427350880000123.0", r#""bad""#] {
            assert_eq!(report(bad).jobs[0].verified_root(), None);
        }
    }

    #[test]
    fn job_reports_distinguish_an_empty_queue_from_a_broken_one() {
        for text in [
            r#"{"version":1}"#, r#"{"version":1,"jobs":null}"#,
            r#"{"version":1,"jobs":[{"state":"running"}]}"#,
            r#"{"version":1,"jobs":[{"id":"1"}]}"#,
            r#"{"version":1,"jobs":[{"id":"1","state":"running"},{"id":"1","state":"waiting"}]}"#,
        ] {
            assert!(Jobs::read(text).is_none());
        }
        assert!(Jobs::read(r#"{"version":1,"jobs":[]}"#).unwrap().jobs.is_empty());
        let jobs = Jobs::read(r#"{"version":1,"at":99,"jobs":[
            {"id":"1-30","state":"finished"},{"id":"2-30","state":"failed"},
            {"id":"3-30","state":"killed"},{"id":"4-30","state":"orphaned"},
            {"id":"5-30","state":"running","name":"cargo test","chat":null,"started":30,"usual_s":120}
        ]}"#).unwrap();
        assert_eq!(jobs.labels().len(), 1);
        assert_eq!(jobs.jobs.len(), 1);
        let live = &jobs.jobs[0];
        assert_eq!(live.description(), "Running tests");
        assert_eq!(live.age().as_deref(), Some("1 min"));
        assert_eq!(live.usual().as_deref(), Some("2 min"));
        assert!(live.whose().is_empty());
    }

    #[test]
    fn job_script_labels_tidy_only_the_filename_and_keep_the_original() {
        for (name, label) in [
            ("python daily_check-images.py", "daily check images"),
            ("node verify_UI.mjs", "verify UI"),
            ("powershell update-set.PS1", "update set"),
            ("bash weekly_report.sh", "weekly report"),
            ("check_parts.py", "check parts"),
            ("python (typed in)", "Python command"),
            ("an explanation with sample.py", "an explanation with sample.py"),
            ("python check.py --extra", "python check.py --extra"),
        ] {
            let job = Job { name: Some(name.into()), ..Job::default() };
            assert_eq!(job.description(), label);
            assert_eq!(job.name(), name);
        }
    }

    #[test]
    fn job_reports_keep_recognised_rows_and_ignore_future_booking_fields() {
        let jobs = Jobs::read(r#"{"version":1,"at":100.992,"new_field":true,"jobs":[
            {"state":"starting","id":"unseen"},
            {"state":"running","id":"1-80","started":80,"booking_id":"a",
             "reserved_ram_gb":2,"bookings":[{"booking_id":"a","reserved_ram_gb":2,"reserved_commit_gb":3,
             "reserved_vram_gb":0,"reserved_since":80.25,"extra":[0,1]}]},
            {"state":"waiting","id":"line-2","booking_id":null,"bookings":[]}
        ]}"#).unwrap();
        assert_eq!(jobs.at, Some(100));
        assert_eq!(jobs.unknown_states, 1);
        assert_eq!(jobs.jobs.len(), 2);
        assert_eq!(jobs.jobs[0].age().as_deref(), Some("20 s"));
        assert_eq!(jobs.jobs[0].booking(), Some("a"));
        assert_eq!(jobs.jobs[1].booking(), None);
        assert!(Jobs::unsupported_version(r#"{"version":2,"jobs":[]}"#));
        assert!(!Jobs::unsupported_version("invalid"));
        assert!(Jobs::read(r#"{"version":1,"at":-0.25,"jobs":[]}"#).is_none());
    }

    #[test]
    fn job_wait_families_have_plain_explanations_and_keep_the_exact_answer() {
        for (raw, phrase) in [
            ("commit charge: 88% now, and 1 x 8.5 GB for compile would make it 97%, above 92%", "set aside"),
            ("CPU: 94% busy, above 90%, so compile waits", "processor is too busy"),
            ("CPU: no reading, so compile waits for a processor check", "can't tell"),
            ("CPU threads: 2 idle", "processor free"),
            ("GPU: 97% busy", "graphics card is too busy"),
            ("GPU: no readings (unavailable)", "can't check"),
            ("GPU temperature: 80 C, at or above 80 C", "cool down"),
            ("line: earlier request asked first", "earlier job"),
            ("line: retrying after quiet time", "checking again"),
            ("starting: 2 running", "running or starting"),
            ("cap: profile allows at most 2", "at once"),
            ("already running: editor", "close first"),
            ("disk: 10 GB free", "free space"),
            ("background: a program is using the graphics card", "graphics card"),
            ("RAM: 4 GB available, 1 GB for agents starting, 2 GB requested, 3 GB kept free", "new agents need 1 GB"),
            ("quiet: time booked", "PC is reserved"),
            ("future: experimental", "Queue details"),
        ] {
            let job = Job { state: Some("waiting".into()), waiting_for: Some(raw.into()), ..Job::default() };
            assert!(job.plain_wait().contains(phrase), "{raw} -> {}", job.plain_wait());
            assert_eq!(job.wait_reason(), Some(raw));
        }
    }

    #[test]
    fn jobs_explain_waiting_and_overruns_without_guessing_a_finish() {
        let mut job = Job {
            state: Some("waiting".into()), place: Some(1), seconds: Some(44.0), usual_s: Some(30.0),
            waiting_for: Some("RAM: 6.7 GB available, 1 x 4.0 GB reservation leaves 2.7 GB, profile 'example' keeps 3.2 GB free".into()),
            ..Job::default()
        };
        assert_eq!(job.timing(), "First in line, waiting 44 s");
        assert_eq!(job.usual().as_deref(), Some("30 s"));
        assert_eq!(job.plain_wait(), "It needs 4.0 GB of memory. That would leave 2.7 GB of the 6.7 GB available, but the queue keeps 3.2 GB free.");
        job.waiting_for = Some("VRAM: 5.6 GB free after what running jobs have booked, 1 x 9.7 GB reservation leaves -4.1 GB, profile 'example' keeps 0.1 GB free".into());
        assert_eq!(job.plain_wait(), "It needs 9.7 GB of graphics memory and 5.6 GB is free. The queue keeps 0.1 GB free.");
        job.state = Some("running".into());
        assert!(job.plain_wait().is_empty());
        assert_eq!(job.timing(), "Running for 44 s");
    }

    #[test]
    fn job_estimates_need_a_known_duration_and_a_running_start() {
        let mut job = Job { started: Some(100), state: Some("running".into()), ..Default::default() };
        assert_eq!(job.purpose(), "No reason given");
        assert!(job.expected_end().is_none());
        job.usual_s = Some(120.0);
        assert!(job.expected_end().is_none(), "Rocker must not make its own prediction");
        job.expected_end = Some(220.75);
        job.reserved_since = Some(101.25);
        assert_eq!(job.since(), Some(101));
        assert_eq!(job.expected_end(), Some(220.75));
        job.paused = Some(true);
        assert!(job.expected_end().is_none());
        job.state = Some("waiting".into());
        assert!(job.expected_end().is_none());
        assert_eq!(job.since(), Some(100));
    }

    #[test]
    fn load_keeps_real_ram_and_bookings_distinct() {
        let jobs = Jobs::read(r#"{
            "version": 1, "at": 1800000000, "line": "One waiting, one running.",
            "pc": {"ram_total_gb": 32.0, "ram_free_gb": 12.0},
            "jobs": [
                {"id": "1-1799999990", "state": "running", "ram_gb": 2.5, "asked_gb": 4.0, "seconds": 10},
                {"id": "line-1", "state": "waiting", "ram_gb": 0.0, "waiting_for": "RAM: 6.1 GB free"}
            ]}"#).unwrap();
        assert_eq!(jobs.pc.memory(), Some((20.0, 32.0)));
        assert_eq!(jobs.at, Some(1_800_000_000));
        assert!(jobs.jobs[0].runs());
        assert_eq!((jobs.jobs[0].ram_gb, jobs.jobs[0].asked_gb), (Some(2.5), Some(4.0)));
        assert!(jobs.jobs[1].waits());
        assert_eq!(jobs.jobs[1].wait_reason(), Some("RAM: 6.1 GB free"));
        assert_eq!(Load { ram_total_gb: Some(8.0), ram_free_gb: Some(9.0), ..Load::default() }.memory(), None);
    }

    #[test]
    fn queue_load_separates_utilization_and_capacity() {
        let jobs = Jobs::read(r#"{
            "version": 1, "jobs": [],
            "pc": {
                "cores_total": 24, "cores_busy": 6.2, "cpu_pct": 27.1, "starting_cpu_threads": 1,
                "gpu_util_pct": 32, "gpu_temp_c": 55, "vram_total_gb": 12, "vram_used_gb": 5.1, "coming_vram_gb": 0.7,
                "slots": {"compile": 1, "local-inference": 0}, "slot_reasons": {"local-inference": "VRAM: booked"},
                "model_server": {"processes": 1, "cores": 3.3, "ram_gb": 5.44, "vram_gb": 8.81}
            }
        }"#).unwrap();
        let load = jobs.pc;
        assert_eq!(load.cpu_utilization(), Some(27.1));
        assert_eq!(load.busy_cores(), Some((6.2, 24)));
        assert_eq!(load.gpu_utilization(), Some(32.0));
        assert_eq!(load.vram(), Some((5.1, 12.0)));
        assert!((load.cpu_after_starts().unwrap() - 16.496).abs() < 0.001);
        assert!((load.vram_after_bookings().unwrap() - 6.2).abs() < 0.001);
        assert_eq!(load.slots.unwrap()["local-inference"], 0);
        assert_eq!(load.slot_reasons.unwrap()["local-inference"], "VRAM: booked");
        let server = load.model_server.unwrap();
        assert_eq!((server.processes, server.cores, server.ram_gb, server.vram_gb), (Some(1), Some(3.3), Some(5.44), Some(8.81)));
    }

    #[test]
    fn legacy_and_null_readings_do_not_invent_headroom() {
        let jobs = Jobs::read(r#"{
            "version": 1, "jobs": [],
            "pc": {"cores_total": 24, "cores_busy": 18, "gpu_util_pct": null, "slots": null,
                   "vram_total_gb": 12, "vram_used_gb": 0, "coming_vram_gb": null, "model_server": null}
        }"#).unwrap();
        let load = jobs.pc;
        assert_eq!(load.busy_cores(), Some((18.0, 24)));
        assert_eq!(load.vram(), Some((0.0, 12.0)));
        assert_eq!(load.cpu_utilization(), None);
        assert_eq!(load.gpu_utilization(), None);
        assert_eq!(load.cpu_after_starts(), None);
        assert_eq!(load.vram_after_bookings(), None);
        assert_eq!(load.slots, None);
        assert_eq!(load.model_server, None);
    }

    #[test]
    fn how_long_reads_like_a_person_would_say_it() {
        assert_eq!([5, 59, 60, 3599, 3600, 11100].map(how_long), ["5 s", "59 s", "1 min", "59 min", "1 h", "3 h 5 min"]);
    }
}
