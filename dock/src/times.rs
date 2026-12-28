//! The clock's words, in Windows' own format for this user, and how long until they next change.

use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Globalization::{DATE_LONGDATE, ENUM_DATE_FORMATS_FLAGS, GetDateFormatEx, GetTimeFormatEx, TIME_NOSECONDS};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::core::{PCWSTR, w};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Now {
    /// "2:45 PM", or "14:45" if that's how he has Windows set.
    pub time: String,
    /// "Sat, Dec 26"
    pub date: String,
    /// "Saturday, December 26, 2026"
    pub date_long: String,
    /// Milliseconds until the minute turns over.
    pub until_next: u32,
}

pub fn now() -> Now {
    // Safety: plain reads of the clock and of this user's formats, into buffers of the sizes given.
    unsafe {
        let t: SYSTEMTIME = GetLocalTime();
        let mut buffer = [0u16; 96];
        let said = |n: i32, b: &[u16; 96]| String::from_utf16_lossy(&b[..(n.max(1) - 1) as usize]);
        let n = GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, Some(&t), PCWSTR::null(), Some(&mut buffer));
        let time = said(n, &buffer);
        let n = GetDateFormatEx(PCWSTR::null(), ENUM_DATE_FORMATS_FLAGS(0), Some(&t), w!("ddd, MMM d"), Some(&mut buffer), PCWSTR::null());
        let date = said(n, &buffer);
        let n = GetDateFormatEx(PCWSTR::null(), DATE_LONGDATE, Some(&t), PCWSTR::null(), Some(&mut buffer), PCWSTR::null());
        let date_long = said(n, &buffer);
        Now { time, date, date_long, until_next: until_next(t.wSecond as u32, t.wMilliseconds as u32) }
    }
}

/// From this many seconds and milliseconds past the minute, how long until the next one. A little is added so the
/// wake-up lands just after the minute and never just before it.
pub fn until_next(seconds: u32, milliseconds: u32) -> u32 {
    60_000 - (seconds.min(59) * 1000 + milliseconds.min(999)) + 15
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_wake_up_is_just_after_the_minute() {
        assert_eq!(until_next(0, 0), 60_015);
        assert_eq!(until_next(59, 999), 16);
        assert_eq!(until_next(30, 500), 29_515);
        // A leap second, or a clock that says 60, never asks for a wait of nothing or less.
        assert!(until_next(60, 1000) > 0);
    }

    #[test]
    fn the_clock_has_words() {
        let n = now();
        assert!(!n.time.is_empty() && !n.date.is_empty() && !n.date_long.is_empty());
        assert!(n.until_next > 0 && n.until_next <= 60_015);
    }
}
