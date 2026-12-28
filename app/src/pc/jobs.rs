//! What the agents are working on: which chat a program belongs to, and what's running or waiting for it.
//!
//! Another tool on this PC knows that and prints it (the format is "The jobs format", version 1, in its own README). Its
//! command is in settings.json as `jobs_command`, and without one the page is just as it was. It's only asked while the page
//! is open. The names of chats are private, so they're shown and never written down.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::Key;

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Jobs {
    version: u32,
    pub at: Option<u64>,
    pub pc: Load,
    pub line: Option<String>,
    pub jobs: Vec<Job>,
    pub chats: Vec<Chat>,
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
    pub name: Option<String>,
    pub project: Option<String>,
    pub chat: Option<Chat>,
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
    pub name: String,
    /// The chat and the project.
    pub note: String,
    /// The job it is. None is a chat.
    pub job: Option<String>,
}

impl Label {
    pub fn is(&self, key: Key) -> bool {
        self.process.0 == key.id && (self.process.1 - seconds(key.born)).abs() <= 1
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

impl Job {
    pub fn runs(&self) -> bool {
        self.state.as_deref() == Some("running")
    }

    pub fn waits(&self) -> bool {
        self.state.as_deref() == Some("waiting")
    }

    pub fn paused(&self) -> bool {
        self.runs() && self.paused == Some(true)
    }

    pub fn position(&self) -> Option<u32> {
        self.place.filter(|p| self.waits() && *p > 0)
    }

    pub fn memory_detail(&self) -> String {
        if !self.runs() {
            return String::new();
        }
        [(self.ram_gb, "resident"), (self.commit_gb, "committed")].into_iter().filter_map(|(value, label)| {
            let n = value.filter(|n| n.is_finite() && *n >= 0.0)?;
            Some(format!("{n:.2} GB {label}"))
        }).collect::<Vec<_>>().join(" · ")
    }

    pub fn name(&self) -> &str {
        known(&self.name).unwrap_or("A job with no name")
    }

    pub fn title(&self) -> Option<&str> {
        self.chat.as_ref().and_then(|c| known(&c.title))
    }

    pub fn project(&self) -> Option<&str> {
        known(&self.project)
    }

    pub fn wait_reason(&self) -> Option<&str> {
        known(&self.waiting_for)
    }

    pub fn age(&self) -> Option<String> {
        self.seconds.filter(|s| *s >= 0.0).map(|s| how_long(s as i64))
    }

    /// The chat title and project, or whichever one is known.
    pub fn whose(&self) -> String {
        [self.title(), self.project()].into_iter().flatten().collect::<Vec<_>>().join(", ")
    }
}

impl Jobs {
    /// None when it isn't the format this reads, so nothing is ever half shown.
    pub fn read(text: &str) -> Option<Jobs> {
        serde_json::from_str::<Jobs>(text).ok().filter(|j| j.version == 1)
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
                Some(Label { process: process(id)?, name: name.clone()?, note: project.clone(), job: None })
            })
        });
        let jobs = self.jobs.iter().filter(|j| !j.waits()).filter_map(|j| {
            Some(Label { process: process(&j.id)?, name: j.name().into(), note: j.whose(), job: Some(j.id.clone()) })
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
    fn a_number_used_again_is_not_the_same_process() {
        let label = &Jobs::read(SAMPLE).unwrap().labels()[0];
        let born = |s: i64| (s + 11_644_473_600) * 10_000_000 + 1234;
        assert!(label.is(Key { id: 2, born: born(1798250000) }));
        assert!(!label.is(Key { id: 2, born: born(1798250060) }) && !label.is(Key { id: 3, born: born(1798250000) }));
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
            "version": 1,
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
            "version": 1,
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
