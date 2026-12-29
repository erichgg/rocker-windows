//! Whether Windows still has everything This PC leans on, for after an update. Several of the parts it uses are ones
//! Microsoft doesn't promise to keep, so each answer is held up against a second, documented way of asking.
//!
//! It only reads. It opens no window, and it never closes, ends, or starts a program.

use std::hint::black_box;
use std::mem::{size_of, zeroed};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId, GetProcessTimes};

use super::apps::{self, Kind};
use super::read::{self, Raw, RawProcess};
use super::{Reader, SHARED, Snapshot, card, size, starts};
use crate::takeover::{State, Takeover};

/// What was looked at, and how it went.
pub type Line = (&'static str, Result<String, String>);

pub fn all() -> Vec<Line> {
    #[cfg(not(feature = "released"))]
    if crate::fake::on() {
        let result = Reader::new(true).read().map_err(|e| e.to_string()).and_then(|s| {
            if s.apps.len() >= 5 && s.apps.iter().all(|a| a.program.is_none()) {
                Ok(format!("{} simulated rows", s.apps.len()))
            } else {
                Err("incomplete stand-in snapshot".into())
            }
        });
        return vec![("This PC fixture", result)];
    }
    // Something to keep the processor busy with, so there's a figure to compare.
    let work = || {
        let (since, mut n) = (Instant::now(), 0u64);
        while since.elapsed() < Duration::from_millis(300) {
            n = black_box(n.wrapping_mul(31).wrapping_add(7));
        }
    };
    let mut reader = Reader::new(false);
    reader.no_helpers();
    // The documented figure is asked before and after, so ours has to be between them however busy the PC is.
    let look = || (own_time().1, read::processes(), own_time().1);
    let (a, first, b) = look();
    let one = reader.read();
    work();
    // This program is so small that a wrong figure would still look close, so it holds more while it's measured.
    let held = std::hint::black_box(vec![1u8; 32 << 20]);
    let (c, last, d) = look();
    let memory = last.as_ref().map_err(|e| e.to_string()).and_then(memory);
    drop(held);
    let two = one.and_then(|_| reader.read());
    let snapshot = two.as_ref().map_err(|e| e.to_string());
    vec![
        ("Processes", last.as_ref().map_err(|e| e.to_string()).and_then(list)),
        ("Processor time", both(&first, &last, |x, y| processor(x, y, c.saturating_sub(b), d - a))),
        ("Memory of one process", memory),
        ("Names of programs", names()),
        ("Folders programs started in", started_in()),
        ("What a browser's parts are for", match apps::inside::finds_its_own_words() {
            Some(true) => Ok("found".into()),
            Some(false) => Err("other words than Windows' documented answer".into()),
            None => Err("nothing was there".into()),
        }),
        ("The table", snapshot.clone().and_then(table)),
        ("Windows' own parts are refused", snapshot.and_then(refused)),
        ("Graphics card", graphics()),
        ("Startup", match starts::list().len() {
            0 => Err("nothing starts with Windows, which can't be right".into()),
            n => Ok(format!("{n} things")),
        }),
        ("Free space", match read::space().first() {
            Some(d) if d.size > 0 && d.free <= d.size => Ok(format!("{} {} free", d.letter, size(d.free))),
            _ => Err("no drive answered".into()),
        }),
        ("Network", read::network().map(|_| "counted".into()).ok_or_else(|| "Windows didn't answer".into())),
        ("Ctrl+Shift+Esc", shortcut()),
    ]
}

fn both<T>(a: &crate::error::Result<Raw>, b: &crate::error::Result<Raw>, then: impl FnOnce(&Raw, &Raw) -> Result<T, String>) -> Result<T, String> {
    match (a, b) {
        (Ok(a), Ok(b)) => then(a, b),
        (Err(e), _) | (_, Err(e)) => Err(e.to_string()),
    }
}

fn me(raw: &Raw) -> Result<&RawProcess, String> {
    let id = unsafe { GetCurrentProcessId() };
    raw.processes.iter().find(|p| p.key.id == id).ok_or_else(|| "this program isn't in the list of processes".into())
}

/// When this program started and the processor time it has used, the documented way.
fn own_time() -> (i64, u64) {
    let whole = |t: FILETIME| (t.dwHighDateTime as i64) << 32 | t.dwLowDateTime as i64;
    unsafe {
        let (mut born, mut ended, mut kernel, mut user): (FILETIME, FILETIME, FILETIME, FILETIME) = zeroed();
        GetProcessTimes(GetCurrentProcess(), &mut born, &mut ended, &mut kernel, &mut user);
        (whole(born), (whole(kernel) + whole(user)) as u64)
    }
}

/// How long ago Windows began this program, in ms.
pub fn age_ms() -> u64 {
    // From 1601 to 1970, in the steps of 100 ns that Windows counts in.
    const TO_1970: i128 = 116_444_736_000_000_000;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as i128 / 100);
    ((now + TO_1970 - own_time().0 as i128) / 10_000).max(0) as u64
}

fn list(raw: &Raw) -> Result<String, String> {
    let me = me(raw)?;
    let file = std::env::current_exe().ok().and_then(|p| Some(p.file_name()?.to_string_lossy().into_owned())).unwrap_or_default();
    if !me.name.eq_ignore_ascii_case(&file) {
        return Err(format!("this program is called {} there, and it's {file}", me.name));
    }
    if me.key.born != own_time().0 {
        return Err("the start time isn't this program's, and ending depends on it".into());
    }
    if me.threads == 0 || me.handles == 0 {
        return Err("threads or handles are missing".into());
    }
    if raw.processes.len() < 20 || !raw.processes.iter().any(|p| p.key.id == 4 && p.name == "System") {
        return Err(format!("only {} processes, or no System", raw.processes.len()));
    }
    Ok(format!("{}", raw.processes.len()))
}

/// All in steps of 100 ns.
fn processor(a: &Raw, b: &Raw, least: u64, most: u64) -> Result<String, String> {
    let used = me(b)?.cpu.saturating_sub(me(a)?.cpu);
    let ms = |t: u64| t / 10_000;
    if ms(most) < 20 {
        return Err("this program got no time to run, so there's nothing to compare".into());
    }
    // Windows counts in steps of about 16 ms.
    if ms(used) + 40 < ms(least) || ms(used) > ms(most) + 40 {
        return Err(format!("{} ms, and Windows' documented figure is {} to {} ms", ms(used), ms(least), ms(most)));
    }
    if b.idle < a.idle || b.interrupts < a.interrupts {
        return Err("time went backwards".into());
    }
    Ok(format!("{} ms, and {} to {} ms the documented way", ms(used), ms(least), ms(most)))
}

fn memory(raw: &Raw) -> Result<String, String> {
    let here = me(raw)?.memory;
    let mut m: PROCESS_MEMORY_COUNTERS_EX2 = unsafe { zeroed() };
    m.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
    if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut m).cast(), m.cb) } == 0 {
        return Err("Windows didn't answer the documented way".into());
    }
    let known = m.PrivateWorkingSetSize as u64;
    // It has asked for some and given some back in between, and a busy Windows takes some away.
    if here == 0 || here.abs_diff(known) > (4 << 20) + known / 10 {
        return Err(format!("{}, and Windows' documented figure is {}", size(here), size(known)));
    }
    Ok(format!("{}, and {} the documented way", size(here), size(known)))
}

fn names() -> Result<String, String> {
    let found = read::program(std::process::id(), &read::drives()).ok_or("Windows didn't say which file this program is")?;
    let real = std::env::current_exe().map_err(|e| e.to_string())?;
    // One of them can be the short form of a folder's name.
    let same = |a: &std::path::Path, b: &std::path::Path| a.canonicalize().ok().zip(b.canonicalize().ok()).is_some_and(|(a, b)| a == b);
    if !same(found.as_ref(), &real) {
        return Err("Windows named another file for this program".into());
    }
    // build.rs names only the finished programs, so the test asks about one of Windows' own files instead.
    let named = if cfg!(test) { std::env::var("SystemRoot").unwrap_or_default() + "\\System32\\kernel32.dll" } else { found };
    if read::about(&named).product.is_empty() { Err("the file doesn't say which product it is".into()) } else { Ok("found".into()) }
}

/// It's read out of a program's own memory, at places Microsoft doesn't promise to keep, and it's how a chat's project is known.
fn started_in() -> Result<String, String> {
    let here = std::env::current_dir().map_err(|e| e.to_string())?;
    let Some(name) = here.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return Ok("not looked at, because this was started at the top of a drive".into());
    };
    match apps::inside::folder(std::process::id()) {
        Some(found) if found.eq_ignore_ascii_case(&name) => Ok("found".into()),
        Some(_) => Err("it's another folder than Windows' documented answer".into()),
        None => Err("nothing was there".into()),
    }
}

fn table(s: &Snapshot) -> Result<String, String> {
    let t = &s.totals;
    let sum = |what: fn(&super::Use) -> f64| s.apps.iter().map(|a| what(&a.using)).sum::<f64>();
    if t.memory_used == 0 || t.memory_used >= t.memory || t.promised == 0 || t.promised > t.promise_limit {
        return Err(format!("{} of {} in use", size(t.memory_used), size(t.memory)));
    }
    if !(t.processor > 0.0 && t.processor <= 100.0) {
        return Err(format!("the processor is at {}%", t.processor));
    }
    if sum(|u| u.memory as f64) != t.memory_used as f64 || (sum(|u| u.processor as f64) - t.processor as f64).abs() > 0.5 {
        return Err("the rows don't add up to the PC".into());
    }
    if s.apps.len() < 3 || !s.apps.iter().any(|a| a.name == SHARED && a.using.memory > 100 << 20) {
        return Err(format!("only {} rows, or nothing shared", s.apps.len()));
    }
    Ok(format!("{} rows, {} and {:.0}%", s.apps.len(), size(t.memory_used), t.processor))
}

fn refused(s: &Snapshot) -> Result<String, String> {
    let owner = |file: &str| s.apps.iter().find(|a| a.parts.iter().flat_map(|p| &p.processes).any(|p| p.file.eq_ignore_ascii_case(file)));
    // Ending any of these stops the PC or signs him out.
    for file in ["System", "csrss.exe", "wininit.exe", "services.exe", "lsass.exe", "winlogon.exe"] {
        match owner(file) {
            Some(a) if matches!(a.kind, Kind::Windows | Kind::Shared) && !a.kind.can_end() => {}
            Some(a) => return Err(format!("{file} counts as part of {}", a.name)),
            None => return Err(format!("{file} isn't in the table")),
        }
    }
    Ok("all six".into())
}

/// A PC without a card has no driver's library either. One with the library and no answer has lost something.
fn graphics() -> Result<String, String> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    if !std::path::Path::new(&root).join("System32\\nvml.dll").exists() {
        return Ok("no NVIDIA card".into());
    }
    match card::Card::open().and_then(|mut c| c.read()) {
        Some(c) if c.memory == 0 || c.used > c.memory || c.busy > 100 => Err(format!("{} of {}", size(c.used), size(c.memory))),
        Some(c) if c.by_process.is_empty() => Err("Windows didn't say which programs use the card".into()),
        Some(c) => Ok(format!("{} of {}", size(c.used), size(c.memory))),
        None => Err("the driver didn't answer".into()),
    }
}

/// Off is fine. On, it has to have something to open.
fn shortcut() -> Result<String, String> {
    match Takeover::default().state().map_err(|e| e.to_string())? {
        State::Off => Ok("opens Windows' own".into()),
        State::Other(program) => Ok(format!("opens another program: {program}")),
        State::On if Takeover::default().ready() => Ok("opens this".into()),
        State::On => Err("it's switched on, and the starter it needs is gone".into()),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn everything_it_leans_on_is_here() {
        let bad: Vec<_> = super::all().into_iter().filter(|(_, r)| r.is_err()).collect();
        assert!(bad.is_empty(), "{bad:?}");
    }
}
