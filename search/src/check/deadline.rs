//! The check can't enforce its own deadline while blocked in Windows.
//! All observations are dated under one lock. No system calls for load,
//! folder reads or searches run under it.
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{GetCurrentProcess, GetSystemTimes};

use super::{Config, SPARE, Verdict, inspect, processor_time, spare};
use crate::watch::{READERS, Read};

#[path = "../../../tools/src/disk/transfers.rs"]
mod transfers;
use transfers::Transfers;

pub(super) const READING: &str = "Reading names";
const LIMIT: Duration = Duration::from_secs(120);
const RECENT: Duration = Duration::from_secs(10);
const SAMPLE: Duration = Duration::from_millis(500);

#[derive(Clone, Copy)]
struct Sample {
    at: Instant,
    idle: u64,
    total: u64,
    cpu: Duration,
    short: bool,
    transfers: Option<Transfers>,
}

impl Sample {
    fn now() -> Option<Self> {
        let [mut idle, mut kernel, mut user] = [FILETIME::default(); 3];
        // SAFETY: Each pointer is a distinct local FILETIME. Kernel includes idle time.
        unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
        let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        let mut m = PROCESS_MEMORY_COUNTERS::default();
        // SAFETY: The process is ours and the output buffer has the supplied size.
        let measured = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut m, size_of::<PROCESS_MEMORY_COUNTERS>() as u32) };
        // Would memory still be short without us?
        let short = measured.is_ok() && spare().saturating_add(m.WorkingSetSize as u64) < SPARE;
        let cpu = processor_time()?;
        let transfers = Transfers::now();
        Some(Self { at: Instant::now(), idle: ticks(idle), total: ticks(kernel) + ticks(user), cpu, short, transfers })
    }

    fn pressure_since(self, old: Self) -> bool {
        let total = self.total.saturating_sub(old.total);
        let ours = self.cpu.saturating_sub(old.cpu).as_nanos() / 100;
        let others = total.saturating_sub(self.idle.saturating_sub(old.idle)).saturating_sub(ours as u64);
        (total > 0 && others * 5 >= total * 4) || (old.short && self.short)
    }
}

#[derive(Default, Clone, Copy)]
struct Worker {
    started: Option<Instant>,
    last: Option<Instant>,
}

struct Step {
    name: &'static str,
    since: Instant,
    workers: [Worker; READERS],
    done: usize,
    failed: bool,
    previous: Option<Sample>,
    pressure: Duration,
    io: Duration,
    cpu: Duration,
    intervals: usize,
}

impl Step {
    fn new(name: &'static str, since: Instant, failed: bool) -> Self {
        Self { name, since, workers: [Worker::default(); READERS], done: 0, failed,
            previous: None, pressure: Duration::ZERO, io: Duration::ZERO, cpu: Duration::ZERO, intervals: 0 }
    }

    fn sample(&mut self, now: Sample) {
        if now.at < self.since || self.previous.is_some_and(|old| old.at >= now.at) { return; }
        let Some(old) = self.previous.replace(now) else { return };
        self.cpu += now.cpu.saturating_sub(old.cpu);
        let gap = now.at - old.at;
        // A delayed sampler or one moment of low memory can't vouch for a whole step.
        if gap > SAMPLE * 4 { return; }
        // Only the folder walk waits on the disk. Outside transfers can't
        // explain slow ranking of names that are already in memory.
        let disk = self.name == READING && now.transfers.zip(old.transfers)
            .is_some_and(|(to, from)| to.heavy_since(from, gap));
        if disk { self.io += gap; }
        if disk || now.pressure_since(old) {
            self.pressure += gap;
            self.intervals += 1;
        }
    }

    fn work(&mut self, at: Instant, worker: usize, event: Read) {
        let w = &mut self.workers[worker];
        match event {
            Read::Started => w.started = Some(at),
            Read::Finished(ok) => {
                self.failed |= w.started.take().is_none_or(|start| at - start > RECENT) || !ok;
                self.done += 1;
                w.last = Some(at);
            }
        }
    }

    fn held_up(&self, at: Instant) -> bool {
        let elapsed = at - self.since;
        self.intervals >= 2 && self.pressure * 2 >= elapsed && self.cpu * 2 < elapsed
            && self.previous.is_some_and(|s| at - s.at <= SAMPLE * 4)
    }

    fn timeout(&self, cutoff: Instant, limit: Duration) -> (Verdict, String) {
        let mut active = 0;
        let mut oldest = Duration::ZERO;
        let mut moving = true;
        for w in self.workers {
            if let Some(started) = w.started {
                active += 1;
                oldest = oldest.max(cutoff - started);
                moving &= w.last.is_some_and(|last| cutoff - last <= RECENT);
            }
        }
        let busy = !self.failed && active > 0 && self.done >= 2 && moving && oldest <= RECENT && self.held_up(cutoff);
        let (verdict, word) = if busy { (Verdict::TooBusyToSay, "BUSY") } else { (Verdict::Broken, "FAILED") };
        let detail = format!("{word}  {} at {}s ({:.1}s here, {} done, {active} active, oldest {:.1}s, external pressure {:.1}s incl. I/O {:.1}s, process CPU {:.1}s)",
            self.name, limit.as_secs(), (cutoff - self.since).as_secs_f64(), self.done, oldest.as_secs_f64(),
            self.pressure.as_secs_f64(), self.io.as_secs_f64(), self.cpu.as_secs_f64());
        (verdict, detail)
    }
}

/// Keep counts and times only, never paths, titles or queries.
pub struct Progress {
    cutoff: Option<Instant>,
    step: Mutex<Step>,
}

impl Progress {
    pub(super) fn new() -> Self {
        Self { cutoff: None, step: Mutex::new(Step::new("Search folders", Instant::now(), false)) }
    }

    pub fn run(&self, config: &Config, say: impl FnMut(&str)) -> Verdict {
        inspect(self, config, say)
    }

    // A timer which first gets scheduled after the deadline sees exactly the
    // last state before it, including the name, worker slots and load samples.
    fn update(&self, clock: impl FnOnce() -> Instant, change: impl FnOnce(&mut Step, Instant)) {
        let mut step = self.step.lock().unwrap();
        let at = clock();
        if self.cutoff.is_none_or(|end| at < end) { change(&mut step, at); }
    }

    pub(super) fn step(&self, name: &'static str) -> &'static str {
        self.update(Instant::now, |s, at| *s = Step::new(name, at, s.failed));
        self.sample();
        name
    }

    pub(super) fn part(&self, name: &'static str) {
        self.update(Instant::now, |s, _| s.name = name);
    }

    pub(super) fn elapsed(&self) -> Duration {
        self.step.lock().unwrap().since.elapsed()
    }

    fn sample(&self) {
        if let Some(now) = Sample::now() {
            self.update(Instant::now, |s, _| s.sample(now));
        }
    }

    pub(super) fn work(&self, worker: usize, event: Read) {
        self.update(Instant::now, |s, at| s.work(at, worker, event));
    }

    pub(super) fn query(&self, hit: bool) {
        self.work(0, Read::Finished(hit));
        self.sample();
    }

    pub(super) fn held_up(&self) -> bool {
        let s = self.step.lock().unwrap();
        !s.failed && s.held_up(Instant::now())
    }

    pub(super) fn failed(&self) {
        self.update(Instant::now, |s, _| s.failed = true);
    }
}

/// For the one-shot --check process only. Return normally if the check beats the clock.
pub fn timed(check: impl FnOnce(&Progress) -> i32) -> i32 {
    bounded(LIMIT, Progress::sample, check)
}

fn bounded(limit: Duration, sample: fn(&Progress), check: impl FnOnce(&Progress) -> i32) -> i32 {
    let mut progress = Progress::new();
    let deadline = Instant::now() + limit;
    progress.cutoff = Some(deadline);
    let progress = Arc::new(progress);
    let watch = progress.clone();
    let (done, wait) = mpsc::channel::<Instant>();
    let timer = std::thread::spawn(move || {
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match wait.recv_timeout(left.min(SAMPLE)) {
                Ok(at) if at < deadline => return,
                Err(mpsc::RecvTimeoutError::Disconnected) => return, // Unwinding, keep the panic.
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => sample(&watch),
                _ => break,
            }
        }
        let (verdict, line) = watch.step.lock().unwrap().timeout(deadline, limit);
        println!("{line}");
        std::process::exit(verdict.code().into());
    });
    let result = check(&progress);
    let _ = done.send(Instant::now());
    timer.join().unwrap();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    // All times here are relative to the start of the check. Other programs
    // use either 90% or 10% of the processor. Search itself gets very little.
    fn replay(busy: bool) -> (Instant, Step) {
        let start = Instant::now();
        let mut s = Step::new("Reading names", start, false);
        for i in 0..120 {
            s.sample(sample(start, i, busy));
        }
        (start, s)
    }

    fn sample(start: Instant, i: u64, busy: bool) -> Sample {
        Sample { at: start + Duration::from_secs(i), idle: i * if busy { 1_000_000 } else { 9_000_000 },
            total: i * 10_000_000, cpu: Duration::from_millis(10 * i), short: false, transfers: None }
    }

    fn good(s: &mut Step, start: Instant, i: u64, worker: usize) {
        s.work(start + Duration::from_secs(i - 1), worker, Read::Started);
        s.work(start + Duration::from_secs(i), worker, Read::Finished(true));
    }

    #[test]
    fn only_sustained_outside_io_can_hold_up_readers_on_an_idle_cpu() {
        let start = Instant::now();
        for mode in ["outside", "own", "mixed", "burst", "missing", "stopped", "ranking"] {
            let mut s = Step::new(if mode == "ranking" { "Finding files" } else { READING }, start, false);
            for i in 0..120 {
                let mut reading = sample(start, i, false);
                let all = (if mode == "burst" { i.min(5) } else { i }) * (512 << 20);
                let own = match mode { "own" => all, "mixed" => i * (400 << 20), _ => 0 };
                if mode != "missing" || i % 2 == 0 {
                    reading.transfers = Some(Transfers { all, before: own, after: own });
                }
                s.sample(reading);
                for worker in 0..READERS {
                    if i != 0 && !(worker == 0 && mode == "stopped") {
                        s.work(reading.at, worker, Read::Finished(true));
                    }
                    if i == 0 || worker != 0 || mode != "stopped" {
                        s.work(reading.at, worker, Read::Started);
                    }
                }
            }
            let (verdict, line) = s.timeout(start + LIMIT, LIMIT);
            println!("{mode}: {line}");
            assert_eq!(verdict.code(), if mode == "outside" { 75 } else { 1 }, "{mode}: {line}");
            assert!(line.len() < 200);
        }
    }

    #[test]
    fn other_readers_cannot_cover_for_a_stuck_one() {
        let (start, mut s) = replay(true);
        s.work(start, 0, Read::Started);
        for i in [112, 116, 119] { good(&mut s, start, i, 1); }
        s.work(start + Duration::from_secs(119), 1, Read::Started);
        assert_eq!(s.timeout(start + LIMIT, LIMIT).0.code(), 1);
        s.workers[0] = Worker::default();
        assert_eq!(s.timeout(start + LIMIT, LIMIT).0.code(), 75);
        s.failed = true;
        assert_eq!(s.timeout(start + LIMIT, LIMIT).0.code(), 1);
    }

    #[test]
    fn two_slow_searches_on_an_idle_pc_are_a_failure() {
        let (start, mut s) = replay(false);
        s.name = "Finding files";
        for i in [0, 59] {
            s.work(start + Duration::from_secs(i), 0, Read::Started);
            s.work(start + Duration::from_secs(i + 59), 0, Read::Finished(true));
        }
        s.work(start + Duration::from_secs(118), 0, Read::Started);
        assert!(!s.held_up(start + LIMIT));
        assert_eq!(s.timeout(start + LIMIT, LIMIT).0.code(), 1);
        // Even recent, short queries need evidence from the PC.
        let (start, mut s) = replay(false);
        for i in [116, 119] { good(&mut s, start, i, 0); }
        s.work(start + Duration::from_secs(119), 0, Read::Started);
        assert_eq!(s.timeout(start + LIMIT, LIMIT).0.code(), 1);
    }

    #[test]
    fn late_timer_sees_only_work_before_the_deadline() {
        let (start, mut s) = replay(true);
        let end = start + LIMIT;
        good(&mut s, start, 117, 0);
        s.work(end - Duration::from_secs(2), 0, Read::Started);
        let p = Progress { cutoff: Some(end), step: Mutex::new(s) };
        let before = p.step.lock().unwrap().timeout(end, LIMIT);
        for ms in [0, 1, 30] {
            p.update(|| end + Duration::from_millis(ms), |s, at| s.work(at, 0, Read::Finished(true)));
        }
        p.update(|| end + Duration::from_millis(31), |s, at| *s = Step::new("Finding apps", at, false));
        let after = p.step.lock().unwrap().timeout(end, LIMIT);
        assert_eq!(before, after);
        assert_eq!(after.0.code(), 1);
        assert!(after.1.contains("Reading names") && after.1.contains("1 done") && after.1.len() < 200);
    }

    #[test]
    fn pressure_must_cover_this_step_and_exclude_our_own_work() {
        let (start, _) = replay(true);
        for mode in ["old", "brief", "ours", "memory", "missing"] {
            let mut s = Step::new("Finding files", start + Duration::from_secs(90), false);
            for i in 0..120 {
                let mut reading = sample(start, i, i < 90 || mode == "ours");
                reading.short = mode == "memory" || (mode == "brief" && i >= 118);
                if mode == "ours" { reading.cpu = Duration::from_millis(400 * i); }
                if mode != "missing" || i < 95 { s.sample(reading); }
            }
            assert_eq!(s.held_up(start + LIMIT), mode == "memory", "{mode}");
        }
    }

    #[test]
    fn a_hang_fails_and_a_starved_search_defers() {
        const CHILD: &str = "ROCKER_SEARCH_DEADLINE_TEST";
        if let Ok(mode) = std::env::var(CHILD) {
            let code = bounded(Duration::from_secs(2), |_| {}, |p| {
                if mode == "stuck" {
                    p.step("Waiting for the watcher");
                } else {
                    // Deterministic external CPU pressure in this child only.
                    let end = p.cutoff.unwrap();
                    let start = end - Duration::from_secs(2);
                    let mut s = Step::new("Finding files", start, false);
                    for i in 0..3 {
                        let mut reading = sample(start, i, true);
                        reading.at = start + Duration::from_millis(i * 750);
                        s.sample(reading);
                    }
                    good(&mut s, start, 1, 0);
                    s.work(start + Duration::from_millis(1100), 0, Read::Started);
                    s.work(start + Duration::from_millis(1200), 0, Read::Finished(true));
                    s.work(start + Duration::from_millis(1300), 0, Read::Started);
                    *p.step.lock().unwrap() = s;
                }
                std::thread::sleep(Duration::from_secs(4));
                0
            });
            std::process::exit(code);
        }
        for (mode, expected, line) in [("stuck", 1, "FAILED  Waiting for the watcher"), ("held", 75, "BUSY  Finding files")] {
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "check::deadline::tests::a_hang_fails_and_a_starved_search_defers", "--nocapture"])
                .creation_flags(0x08000000) // CREATE_NO_WINDOW
                .env(CHILD, mode)
                .env("DESK_TEST_NAME", format!("search{}{}", std::process::id(), mode))
                .output().unwrap();
            let said = String::from_utf8_lossy(&output.stdout);
            let last = said.lines().last().unwrap();
            println!("exit {:?}: {last}", output.status.code());
            assert_eq!(output.status.code(), Some(expected), "{said}");
            assert!(last.contains(line) && last.len() < 200, "{said}");
        }
        assert_eq!(timed(|_| 1), 1);
        assert_eq!(timed(|_| 0), 0);
    }
}
