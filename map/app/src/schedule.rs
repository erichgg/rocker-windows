//! Read only the registration and last result. Never inspect an action or its arguments.
//! https://learn.microsoft.com/windows/win32/api/taskschd/nn-taskschd-iregisteredtask
//! https://learn.microsoft.com/windows/win32/taskschd/task-scheduler-error-and-success-constants
use crate::tree::{Kind, State, Tree, What};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub name: String,
    pub state: State,
    pub at: Option<i64>,
    pub why: String,
    pub code: i32,
    pub next: Option<i64>,
    pub log: Option<String>,
    path: String,
}

struct Task {
    name: String, path: String, enabled: bool, running: bool, last: Option<i64>,
    result: i32, next: Option<i64>, missed: i32,
}

fn microsoft(path: &str) -> bool {
    path.trim_start_matches('\\').split('\\').next().is_some_and(|s| s.eq_ignore_ascii_case("Microsoft"))
}

fn problem(task: Task) -> Option<Problem> {
    if !task.enabled || microsoft(&task.path) { return None }
    // SCHED_S_* reports a scheduler status, not an exit code from the program.
    let failed = !task.running && !matches!(task.result, 0 | 0x41300..=0x41308 | 0x4131b | 0x4131c | 0x41325);
    let missed = match task.missed {
        1 => "Windows recorded one missed run.".to_string(),
        n if n > 1 => format!("Windows recorded {n} missed runs."),
        _ => String::new(),
    };
    let (state, why) = if failed {
        let code = if task.result < 0 { format!("0x{:08X}", task.result as u32) } else { task.result.to_string() };
        let mut why = format!("It ended with code {code}. No reason was recorded.");
        if !missed.is_empty() { why.push(' '); why.push_str(&missed) }
        (State::Failed, why)
    } else if !missed.is_empty() { (State::Missed, missed) } else { return None };
    Some(Problem { name: task.name, state, at: task.last, code: task.result, next: task.next, log: None, why, path: task.path })
}

#[derive(Clone, PartialEq, Eq)]
pub enum Report {
    Unavailable,
    Ready(Vec<Problem>),
}

impl Report {
    pub fn attach(&self, t: &mut Tree) {
        let Self::Ready(rows) = self else { return };
        if rows.is_empty() || t.nodes.is_empty() { return }
        let area = t.add(0, "scheduled", What::Area, Kind::Area, "Scheduled jobs".into(), 22.);
        t.nodes[area as usize].usual = true;
        let date = |at: i64| chrono::DateTime::from_timestamp(at, 0)
            .map(|d| d.with_timezone(&chrono::Local).format("%d %b %H:%M").to_string());
        for row in rows {
            let id = format!("scheduled:{}", row.path);
            let i = t.add(area, &id, What::Job, Kind::Chat, row.name.clone(), 22.);
            let n = &mut t.nodes[i as usize];
            n.state = row.state;
            let label = if row.state == State::Missed { "Missed" } else { "Failed" };
            let next = row.next.and_then(date).map_or("No next run listed".into(), |d| format!("Next run {d}"));
            n.say = format!("{label}. {} {next}", row.why);
            n.time = row.at.unwrap_or_default();
            n.when = row.at.and_then(date).map_or(String::new(), |d| format!("Last run {d}"));
            n.path = row.log.as_deref().map(Into::into);
        }
        t.heat_one(area as usize);
        t.nodes[area as usize].hot = if rows.iter().any(|p| p.state == State::Failed) { State::Failed } else { State::Missed };
    }
}

// Windows returns local Automation DATEs. A zero or sentinel is not a date to show.
fn stamp(days: f64) -> Option<i64> {
    if !days.is_finite() || days <= 25569. { return None }
    chrono::DateTime::from_timestamp(((days - 25569.) * 86400.).round() as i64, 0)?
        .naive_utc().and_local_timezone(chrono::Local).single().map(|v| v.timestamp())
}

fn read() -> windows::core::Result<Vec<Problem>> {
    use windows::Win32::System::{Com::*, TaskScheduler::*, Variant::VARIANT};
    use windows::core::BSTR;
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) { unsafe { CoUninitialize() } }
    }
    // SAFETY: all interfaces and their Automation values stay on this thread, and drop before COM.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let _com = Apartment;
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        let empty = VARIANT::default();
        service.Connect(&empty, &empty, &empty, &empty)?;
        let mut pending = vec![service.GetFolder(&BSTR::from("\\"))?];
        let mut rows = vec![];
        while let Some(folder) = pending.pop() {
            let sub = folder.GetFolders(0)?;
            for i in 1..=sub.Count()? {
                let child = sub.get_Item(&VARIANT::from(i))?;
                if !microsoft(&child.Path()?.to_string()) { pending.push(child) }
            }
            let jobs = folder.GetTasks(TASK_ENUM_HIDDEN.0)?;
            for i in 1..=jobs.Count()? {
                let job = jobs.get_Item(&VARIANT::from(i))?;
                if !job.Enabled()?.as_bool() { continue }
                let task = Task {
                    name: job.Name()?.to_string(), path: job.Path()?.to_string(), enabled: true,
                    running: job.State()? == TASK_STATE_RUNNING, last: stamp(job.LastRunTime()?),
                    result: job.LastTaskResult()?, next: stamp(job.NextRunTime()?), missed: job.NumberOfMissedRuns()?,
                };
                if let Some(row) = problem(task) { rows.push(row) }
            }
        }
        rows.sort_by(|a,b| b.at.cmp(&a.at).then(a.path.cmp(&b.path)));
        Ok(rows)
    }
}

static LATEST: Mutex<(u64, Option<Arc<Report>>)> = Mutex::new((0, None));

pub fn latest() -> (u64, Option<Arc<Report>>) {
    LATEST.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn publish(report: Report) {
    let mut last = LATEST.lock().unwrap_or_else(|e| e.into_inner());
    if last.1.as_deref() == Some(&report) { return }
    last.0 = last.0.wrapping_add(1);
    last.1 = Some(Arc::new(report));
    drop(last);
    collect::check_now();
}

/// A window owns the receiver. Dropping it at close wakes the worker, even halfway through a minute.
pub fn start() -> Option<std::sync::mpsc::Sender<()>> {
    if cfg!(test) || std::env::var_os("PC_MAP_PRACTICE").is_some() || std::env::var_os("PC_MAP_KNOWLEDGE").is_some() { return None }
    let (tx, rx) = std::sync::mpsc::channel();
    let started = std::thread::Builder::new().name("scheduled jobs".into()).spawn(move || {
        crate::pc::rank(false);
        loop {
            let time = Instant::now();
            let report = match read() { Ok(rows) => Report::Ready(rows), Err(_) => Report::Unavailable };
            if latest().1.as_deref() != Some(&report) {
                crate::save::note(&format!("scheduled jobs read in {} ms, list available {}", time.elapsed().as_millis(), matches!(report, Report::Ready(_))));
                publish(report);
            }
            if rx.recv_timeout(Duration::from_secs(60)) != Err(std::sync::mpsc::RecvTimeoutError::Timeout) { break }
        }
    });
    if started.is_err() { publish(Report::Unavailable); return None }
    Some(tx)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(code: i32, missed: i32) -> Task {
        Task { path: "\\House\\Backup".into(), name: "Backup".into(), enabled: true, running: false,
               last: Some(1_730_000_000), result: code, next: Some(1_730_003_600), missed }
    }

    #[test]
    fn scheduler_status_is_not_an_exit_code() {
        assert!(start().is_none());
        for code in [0, 0x41300, 0x41301, 0x41302, 0x41303, 0x41304, 0x41305, 0x41306, 0x41307, 0x41308, 0x4131b, 0x4131c, 0x41325] {
            assert!(problem(fixture(code, 0)).is_none());
        }
        assert!(problem(Task { enabled:false, ..fixture(1, 2) }).is_none());
        assert!(problem(Task { running:true, ..fixture(2, 0) }).is_none());
        assert!(problem(Task { path:"\\MiCroSoft\\Windows\\One".into(), ..fixture(1, 2) }).is_none());
        assert!(!microsoft("\\Microsoft Tools\\One"));
        assert_eq!(stamp(0.), None);
        assert_eq!(stamp(f64::NAN), None);
        assert!(stamp(46000.25).is_some());
    }

    #[test]
    fn failure_and_missed_runs_are_separate_and_the_reason_is_honest() {
        let one = problem(fixture(1,0)).unwrap();
        assert_eq!(one.why, "It ended with code 1. No reason was recorded.");
        assert!(one.log.is_none());
        let two = problem(Task { path:"\\Other\\Backup".into(), ..fixture(0,2) }).unwrap();
        assert_eq!(two.state, State::Missed);
        assert!(two.why.contains("2 missed"));
        let mut t = Tree::default();
        t.add(crate::tree::NONE,"pc",What::Pc,Kind::Pc,"PC".into(),250.);
        Report::Ready(vec![one,two]).attach(&mut t);
        assert_ne!(t.nodes[2].key,t.nodes[3].key);
        assert_eq!(t.nodes[2].state, State::Failed);
        assert_eq!(t.nodes[3].state, State::Missed);
        assert!(t.nodes[3].say.contains("Next run"));
        assert_eq!(t.nodes[1].hot,State::Failed);
        assert!(!t.nodes[1].open);
    }
}

#[test]
fn synthetic_cost() {
    let began = Instant::now();
    for _ in 0..100 {
        let mut t = Tree::default();
        t.add(crate::tree::NONE,"pc",What::Pc,Kind::Pc,"PC".into(),250.);
        let entries = (0..1000).filter_map(|i| problem(Task {
            path: format!("\\Sample\\Task{i}"), name: format!("Task{i}"), enabled: true, running: false,
            last: Some(1730000000), result: (i%50 == 0) as i32, next: Some(1730300000), missed: (i%33 == 0) as i32,
        })).collect::<Vec<_>>();
        let count = entries.len();
        Report::Ready(entries).attach(&mut t);
        assert_eq!(t.nodes.len(), count+2);
    }
    eprintln!("1,000 invented tasks, mean {:.3} ms to classify and attach, no COM", began.elapsed().as_secs_f64()*10.);
}
