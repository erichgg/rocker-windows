//! Shared by the disk scanner and the Search diagnostic. Use only aggregate
//! byte counts, with no drive handles or file names.

use std::time::Duration;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessIoCounters, IO_COUNTERS};

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: u32, buffer: *mut core::ffi::c_void, size: u32, needed: *mut u32) -> i32;
}

#[derive(Clone, Copy)]
pub(super) struct Transfers {
    pub(super) all: u64,
    pub(super) before: u64,
    pub(super) after: u64,
}

impl Transfers {
    pub(super) fn now() -> Option<Self> {
        let own = || {
            let mut io = IO_COUNTERS::default();
            // SAFETY: The process is ours and io is a writable local structure.
            unsafe { GetProcessIoCounters(GetCurrentProcess(), &mut io) }.ok()?;
            io.ReadTransferCount.checked_add(io.WriteTransferCount)
        };
        let mut counters = [0u64; 128];
        let mut bytes = 0;
        let before = own()?;
        // SystemPerformanceInformation starts with idle time followed by read and write bytes.
        // SAFETY: Both output buffers live through the call. Reject short or unavailable data.
        let result = unsafe {
            NtQuerySystemInformation(2, counters.as_mut_ptr().cast(), size_of_val(&counters) as u32, &mut bytes)
        };
        if result != 0 || bytes < 24 { return None; }
        Some(Self { all: counters[1].checked_add(counters[2])?, before, after: own()? })
    }

    pub(super) fn heavy_since(self, old: Self, elapsed: Duration) -> bool {
        // Subtract the widest interval for our process, so reads on either
        // side of a system sample can never look like another program's work.
        if elapsed.is_zero() || self.before < old.after { return false; }
        let others = self.all.saturating_sub(old.all).saturating_sub(self.after.saturating_sub(old.before));
        others as f64 >= elapsed.as_secs_f64() * (256 << 20) as f64
    }
}
