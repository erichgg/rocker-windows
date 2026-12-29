//! Yield to sustained activity, ignoring the scanner's own CPU and transfers.
//! The first two samples are gathered while doing useful work, never by sleeping on tab open.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes, GetSystemTimes};

#[path = "transfers.rs"]
mod transfers;
use transfers::Transfers;

#[derive(Clone, Copy, Default)]
struct Sample {
    total: u64,
    idle: u64,
    own: u64,
    transfers: Option<Transfers>,
}

impl Sample {
    fn now() -> Option<Self> {
        let [mut idle, mut core, mut user, mut start, mut end, mut k, mut u] = [FILETIME::default(); 7];
        // SAFETY: All output pointers are to live buffers of the specified sizes. The process is our own.
        unsafe {
            GetSystemTimes(Some(&mut idle), Some(&mut core), Some(&mut user)).ok()?;
            let me = GetCurrentProcess();
            GetProcessTimes(me, &mut start, &mut end, &mut k, &mut u).ok()?;
        }
        let transfers = Transfers::now();
        let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        Some(Self { total: ticks(core) + ticks(user), idle: ticks(idle), own: ticks(k) + ticks(u), transfers })
    }

    fn busy_since(self, last: Self, elapsed: Duration) -> bool {
        let total = self.total.saturating_sub(last.total);
        let other = total.saturating_sub(self.idle.saturating_sub(last.idle)).saturating_sub(self.own.saturating_sub(last.own));
        let cpu = total > 0 && other as f64 >= 0.90 * total as f64;
        let io = self.transfers.zip(last.transfers).is_some_and(|(now, old)| now.heavy_since(old, elapsed));
        cpu || io
    }
}

#[derive(Default)]
struct Monitor {
    last: Option<(Instant, Sample)>,
    consecutive: u8,
}

impl Monitor {
    fn check(&mut self, now: Instant, read: impl FnOnce() -> Option<Sample>) -> bool {
        if self.last.is_some_and(|(at, _)| now.duration_since(at) < Duration::from_millis(200)) {
            return self.consecutive >= 2;
        }
        let Some(sample) = read() else { *self = Self::default(); return false };
        let busy = self.last.replace((now, sample)).is_some_and(|(at, last)| {
            let elapsed = now.duration_since(at);
            elapsed < Duration::from_secs(5) && sample.busy_since(last, elapsed)
        });
        self.consecutive = if busy { self.consecutive.saturating_add(1) } else { 0 };
        self.consecutive >= 2
    }
}

pub(super) fn heavy() -> bool {
    thread_local! { static LOAD: RefCell<Monitor> = RefCell::default(); }
    LOAD.with(|state| state.borrow_mut().check(Instant::now(), Sample::now))
}

#[test]
fn sustained_other_work_yields_but_one_burst_or_our_own_work_doesnt() {
    for (idle, own, io, ours, expected) in [(5,0,0,0,true), (5,60,0,0,false), (60,0,80,0,true), (60,0,80,70,false)] {
        let mut monitor = Monitor::default();
        let at = Instant::now();
        for i in 0..=2u64 {
            let transfers = Some(Transfers { all: io*i << 20, before: ours*i << 20, after: ours*i << 20 });
            let sample = Sample { total: 100*i, idle: idle*i, own: own*i, transfers };
            assert_eq!(monitor.check(at + Duration::from_millis(250*i), || Some(sample)), expected && i == 2);
        }
        assert!(!monitor.check(at + Duration::from_secs(1), || Some(Sample::default())));
    }
}
