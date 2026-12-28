//! When an app was last opened. There are two places to look.
//!
//! UNDOCUMENTED: Windows notes what's opened from the Start menu, the taskbar, or a folder in a part of the registry that
//! Microsoft doesn't describe. If its shape is ever anything but the one known here, nothing in it is used, and the page
//! says "Windows can't say". A wrong date would be worse.
//!
//! Desk Control's own note is the other. Once a minute it gets the programs that have a window open (open_now.rs).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Shell::{KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath};
use windows::core::GUID;

use super::reg::{Pc, one};
use crate::disk::day::Day;

const NOTED: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\UserAssist";
/// The one shape known: version 5, and 72 bytes a line, with the time at 60.
const VERSION: u32 = 5;
const LINE: usize = 72;
const TIME: usize = 60;
/// Lines about the record itself, which have a shape of their own.
const ABOUT_ITSELF: &str = "UEME_";

/// What Windows noted: the app's id, its program, or its shortcut, in lower case, and the day.
pub fn from_windows(pc: &Pc) -> Result<Vec<(String, Day)>, &'static str> {
    let all = pc.him.open(NOTED).ok_or("the record isn't there")?;
    let mut found = vec![];
    let mut any = false;
    for list in all.keys() {
        let Some(key) = all.inside(&list) else { continue };
        let Some(lines) = key.inside("Count").map(|c| c.values()) else { continue };
        if one(&key.values(), "Version").and_then(|v| v.number()) != Some(VERSION) {
            return Err("its version isn't the one we know");
        }
        any = true;
        for line in lines {
            let name = turned(&line.name);
            if name.starts_with(ABOUT_ITSELF) {
                continue;
            }
            if line.bytes.len() != LINE {
                return Err("its lines aren't the shape we know");
            }
            let time = u64::from_le_bytes(line.bytes[TIME..TIME + 8].try_into().unwrap());
            // Nothing there means only that it was seen, not when.
            if time == 0 {
                continue;
            }
            let day = local_day(time).filter(|d| d.year >= 2006 && *d <= Day::today().plus(1)).ok_or("a time in it makes no sense")?;
            found.push((expanded(&name).to_lowercase(), day));
        }
    }
    if any { Ok(found) } else { Err("the record is empty") }
}

/// Windows writes the names with each letter moved 13 places.
pub fn turned(name: &str) -> String {
    let turn = |c: char, a: u8| ((c as u8 - a + 13) % 26 + a) as char;
    name.chars()
        .map(|c| match c {
            'a'..='z' => turn(c, b'a'),
            'A'..='Z' => turn(c, b'A'),
            _ => c,
        })
        .collect()
}

/// `{6D809377-...}\App\app.exe`, where the first part is Windows' number for a folder.
fn expanded(name: &str) -> String {
    let Some((number, rest)) = name.strip_prefix('{').and_then(|n| n.split_once("}\\")) else { return name.to_string() };
    let hex: String = number.chars().filter(|c| *c != '-').collect();
    let Some(id) = u128::from_str_radix(&hex, 16).ok().filter(|_| hex.len() == 32) else { return name.to_string() };
    unsafe {
        let Ok(folder) = SHGetKnownFolderPath(&GUID::from_u128(id), KF_FLAG_DONT_VERIFY, None) else { return name.to_string() };
        let path = format!("{}\\{rest}", folder.to_string().unwrap_or_default());
        CoTaskMemFree(Some(folder.0 as *const _));
        path
    }
}

/// The day here, on that day's own summer or winter time.
fn local_day(time: u64) -> Option<Day> {
    let time = FILETIME { dwLowDateTime: time as u32, dwHighDateTime: (time >> 32) as u32 };
    let (mut there, mut here) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        FileTimeToSystemTime(&time, &mut there).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &there, &mut here).ok()?;
    }
    Some(Day { year: here.wYear as i32, month: here.wMonth as u32, day: here.wDay as u32 })
}

/// Desk Control's own note: the last day each program had a window open. One line each, "2026-12-26 c:\app\app.exe".
pub struct Notes {
    file: PathBuf,
    seen: HashMap<String, Day>,
}

/// A program not seen for this long is dropped, so the file never grows for ever.
const KEPT: i64 = 730;

impl Notes {
    /// A line that isn't right is left out. The rest still count.
    pub fn open(file: &Path) -> Notes {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let line = |l: &str| Some((l.get(11..)?.to_string(), Day::read(l.get(..10)?)?));
        Notes { file: file.into(), seen: text.lines().filter_map(line).filter(|(p, d)| p.contains('\\') && *d <= Day::today()).collect() }
    }

    /// Call with every program he has open. It writes only when a program is new
    /// today, so a few times a day.
    pub fn running<'a>(&mut self, programs: impl IntoIterator<Item = &'a str>) -> std::io::Result<()> {
        self.on(Day::today(), programs)
    }

    pub fn on<'a>(&mut self, today: Day, programs: impl IntoIterator<Item = &'a str>) -> std::io::Result<()> {
        let mut new = false;
        for p in programs {
            let p = p.to_lowercase();
            // Windows' own come and go all day, and none of them is an app on the page.
            if p.contains('\\') && !p.starts_with("c:\\windows\\") && self.seen.get(&p) != Some(&today) {
                self.seen.insert(p, today);
                new = true;
            }
        }
        if !new {
            return Ok(());
        }
        self.seen.retain(|_, day| today.number() - day.number() <= KEPT);
        let mut lines: Vec<String> = self.seen.iter().map(|(p, d)| format!("{:04}-{:02}-{:02} {p}\n", d.year, d.month, d.day)).collect();
        lines.sort();
        // Whole or not at all, so a power cut can't leave half a note.
        let half = self.file.with_extension("new");
        std::fs::write(&half, lines.concat())?;
        std::fs::rename(half, &self.file)
    }

    pub fn all(&self) -> impl Iterator<Item = (&str, Day)> {
        self.seen.iter().map(|(p, d)| (p.as_str(), *d))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_turn_back() {
        assert_eq!(turned("Zvpebfbsg.Jvaqbjf"), "Microsoft.Windows");
        assert_eq!(expanded("{6D809377-6AF0-444B-8957-A3773F02200E}\\A\\a.exe").to_lowercase(), "c:\\program files\\a\\a.exe");
        assert_eq!(expanded("{not a number}\\a.exe"), "{not a number}\\a.exe");
    }

    #[test]
    fn our_own_note_is_kept_and_a_bad_line_is_left_out() {
        let file = std::env::temp_dir().join(format!("desk-tools-notes-{}.txt", std::process::id()));
        std::fs::write(&file, "2026-12-01 c:\\a\\a.exe\nrubbish\n2026-13-01 c:\\b\\b.exe\n9999-01-01 c:\\c\\c.exe\n").unwrap();
        let mut notes = Notes::open(&file);
        assert_eq!(notes.all().count(), 1);
        let day = Day::read("2026-12-26").unwrap();
        notes.on(day, ["C:\\A\\a.exe", "C:\\Windows\\explorer.exe", "D:\\New\\n.exe"]).unwrap();
        let again = Notes::open(&file);
        let mut all: Vec<_> = again.all().filter(|(_, d)| *d == day).map(|(p, _)| p.to_string()).collect();
        all.sort();
        assert_eq!(all, ["c:\\a\\a.exe", "d:\\new\\n.exe"]);
        let written = std::fs::metadata(&file).unwrap().modified().unwrap();
        notes.on(day, ["C:\\A\\a.exe"]).unwrap();
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), written, "nothing new is never written");
        std::fs::remove_file(file).unwrap();
    }
}
