//! Yield to sustained activity, ignoring the scanner's own CPU and transfers.
//! The first two samples are gathered while doing useful work, never by sleeping on tab open.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessIoCounters, GetProcessTimes, GetSystemTimes, IO_COUNTERS};

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: u32, buffer: *mut core::ffi::c_void, size: u32, needed: *mut u32) -> i32;
}

#[derive(Clone, Copy, Default)]
struct Sample {
    total: u64,
    idle: u64,
    own: u64,
    transfers: Option<(u64, u64)>,
}

impl Sample {
    fn now() -> Option<Self> {
        let [mut idle, mut core, mut user, mut start, mut end, mut k, mut u] = [FILETIME::default(); 7];
        let mut io = IO_COUNTERS::default();
        let mut counters = [0u64; 128];
        let mut bytes = 0;
        // SystemPerformanceInformation starts with idle time and the read/write/other transfer counts.
        // As in the PC page's kernel reader, this is optional. Ignore short or unavailable results.
        // SAFETY: All output pointers are to live buffers of the specified sizes. The process is our own.
        let transfers = unsafe {
            GetSystemTimes(Some(&mut idle), Some(&mut core), Some(&mut user)).ok()?;
            let me = GetCurrentProcess();
            GetProcessTimes(me, &mut start, &mut end, &mut k, &mut u).ok()?;
            (GetProcessIoCounters(me, &mut io).is_ok()
                && NtQuerySystemInformation(2, counters.as_mut_ptr().cast(), size_of_val(&counters) as u32, &mut bytes) == 0 && bytes >= 24)
                .then(|| (counters[1].saturating_add(counters[2]), io.ReadTransferCount.saturating_add(io.WriteTransferCount)))
        };
        let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        Some(Self { total: ticks(core) + ticks(user), idle: ticks(idle), own: ticks(k) + ticks(u), transfers })
    }

    fn busy_since(self, last: Self, elapsed: Duration) -> bool {
        let total = self.total.saturating_sub(last.total);
        let other = total.saturating_sub(self.idle.saturating_sub(last.idle)).saturating_sub(self.own.saturating_sub(last.own));
        let cpu = total > 0 && other as f64 >= 0.90 * total as f64;
        let io = self.transfers.zip(last.transfers).is_some_and(|((all, own), (was, ours))| {
            let bytes = all.saturating_sub(was).saturating_sub(own.saturating_sub(ours));
            bytes as f64 >= elapsed.as_secs_f64() * (256 << 20) as f64
        });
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
            let sample = Sample { total: 100*i, idle: idle*i, own: own*i, transfers: Some((io*i << 20, ours*i << 20)) };
            assert_eq!(monitor.check(at + Duration::from_millis(250*i), || Some(sample)), expected && i == 2);
        }
        assert!(!monitor.check(at + Duration::from_secs(1), || Some(Sample::default())));
    }
}
