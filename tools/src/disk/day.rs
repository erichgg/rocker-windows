//! Days, without a crate for it.

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Day {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

impl Day {
    /// From "2026-12-26".
    pub fn read(text: &str) -> Option<Day> {
        let mut parts = text.split('-');
        let mut next = |digits: usize| parts.next().filter(|p| p.len() == digits && p.bytes().all(|b| b.is_ascii_digit())).and_then(|p| p.parse::<u32>().ok());
        let day = Day { year: next(4)? as i32, month: next(2)?, day: next(2)? };
        // Turning it into a number and back finds a 31 February.
        (parts.next().is_none() && (1..=12).contains(&day.month) && Day::of_number(day.number()) == day).then_some(day)
    }

    pub fn today() -> Day {
        Day::now().0
    }

    /// Today, and the time as "02:47:53".
    pub fn now() -> (Day, String) {
        // SAFETY: it takes nothing and gives back a plain value.
        let now = unsafe { GetLocalTime() };
        (Day { year: now.wYear as i32, month: now.wMonth as u32, day: now.wDay as u32 }, format!("{:02}:{:02}:{:02}", now.wHour, now.wMinute, now.wSecond))
    }

    /// The day a moment fell on here, from seconds since 1970. None for 0, which is "Windows didn't say".
    pub fn of_seconds(seconds: u32) -> Option<Day> {
        Day::moment(seconds).map(|(day, _)| day)
    }

    /// The same, with the time as "19:20".
    pub fn moment(seconds: u32) -> Option<(Day, String)> {
        if seconds == 0 {
            return None;
        }
        let time = (seconds as u64 + 11_644_473_600) * 10_000_000;
        let time = FILETIME { dwLowDateTime: time as u32, dwHighDateTime: (time >> 32) as u32 };
        let (mut world, mut here) = (SYSTEMTIME::default(), SYSTEMTIME::default());
        // SAFETY: all three are plain values of ours that live through both calls. No time zone given means his own.
        unsafe { FileTimeToSystemTime(&time, &mut world).and_then(|()| SystemTimeToTzSpecificLocalTime(None, &world, &mut here)) }.ok()?;
        Some((Day { year: here.wYear as i32, month: here.wMonth as u32, day: here.wDay as u32 }, format!("{:02}:{:02}", here.wHour, here.wMinute)))
    }

    /// "2026-12-26"
    pub fn dashed(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// Days since 1 January 1970.
    pub fn number(self) -> i64 {
        let y = self.year as i64 - (self.month <= 2) as i64;
        let era = y.div_euclid(400);
        let of_era = y - era * 400;
        let of_year = (153 * ((self.month as i64 + 9) % 12) + 2) / 5 + self.day as i64 - 1;
        era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
    }

    pub fn of_number(n: i64) -> Day {
        let n = n + 719_468;
        let era = n.div_euclid(146_097);
        let of_era = n - era * 146_097;
        let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
        let of_year = of_era - (365 * year + year / 4 - year / 100);
        let month = (5 * of_year + 2) / 153;
        let day = (of_year - (153 * month + 2) / 5 + 1) as u32;
        let month = if month < 10 { month + 3 } else { month - 9 } as u32;
        Day { year: (year + era * 400) as i32 + (month <= 2) as i32, month, day }
    }

    pub fn plus(self, days: i64) -> Day {
        Day::of_number(self.number() + days)
    }

    /// "26 Dec"
    pub fn short(self) -> String {
        format!("{} {}", self.day, MONTHS[self.month as usize - 1])
    }

    /// "26 Dec", with the year when it isn't this one.
    pub fn text(self, today: Day) -> String {
        if self.year == today.year { self.short() } else { format!("{} {}", self.short(), self.year) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_count_and_read_right() {
        assert_eq!(Day { year: 1970, month: 1, day: 1 }.number(), 0);
        for n in -200_000..200_000 {
            assert_eq!(Day::of_number(n).number(), n);
        }
        let last = Day::read("2026-12-26").unwrap();
        assert_eq!(last.plus(7).text(last), "2 Jan 2027");
        assert_eq!(last.plus(-3).text(last), "23 Dec");
        assert_eq!(["2026-02-30", "2026-13-01", "26-12-01", "2026-12-26-1", ""].map(Day::read), [None; 5]);
        assert!(Day::today() > last.plus(-1));
        // Noon is the same day in every time zone but the two furthest east.
        let noon = Day::of_seconds(1_798_243_200 + 43_200).unwrap();
        assert!((noon.dashed().as_str(), Day::of_seconds(0)) == ("2026-12-26", None) || noon == last.plus(1));
        assert_eq!(Day::read(&last.dashed()), Some(last));
    }
}
