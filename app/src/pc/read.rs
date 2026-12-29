//! The questions put to Windows. One call covers every process, so a reading costs a few milliseconds.

use std::collections::HashMap;
use std::ffi::c_void;
use std::io::Read;
use std::mem::{size_of, zeroed};
use std::process::{Child, Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use windows_sys::Wdk::System::SystemInformation::NtQuerySystemInformation;
use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, QueryDosDeviceW};
use windows_sys::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows_sys::Win32::System::SystemInformation::{GetNativeSystemInfo, GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

use super::Key;
use crate::error::{Error, Result};

const PROCESS_INFORMATION: i32 = 5;
const PROCESS_ID_INFORMATION: i32 = 88;
const TOO_SMALL: i32 = 0xC0000004u32 as i32;
const DRIVE_FIXED: u32 = 3;

#[derive(Debug, Clone)]
pub struct Raw {
    pub processes: Vec<RawProcess>,
    /// Time every processor thread together has spent idle, in 100 ns steps.
    pub idle: u64,
    /// The same, spent on the hardware's own calls for attention, which belong to no process.
    pub interrupts: u64,
}

#[derive(Debug, Clone)]
pub struct RawProcess {
    pub key: Key,
    pub parent: u32,
    pub name: String,
    /// 100 ns steps.
    pub cpu: u64,
    /// Memory in use that nothing else shares. It's the figure Windows' own Task Manager lists.
    pub memory: u64,
    pub io: u64,
    pub threads: u32,
    pub handles: u32,
    pub session: u32,
}

fn failed(what: &'static str) -> Error {
    Error::Windows { what, code: std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32 }
}

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Every process there is, in the order Windows keeps them.
pub fn processes() -> Result<Raw> {
    // Enough for about 1,000 processes. It's handed back to Windows as soon as this ends.
    let mut buffer: Vec<u64> = Vec::new();
    let mut size = 2 << 20;
    loop {
        buffer.reserve_exact(size / 8);
        let mut needed = 0;
        let status = unsafe { NtQuerySystemInformation(PROCESS_INFORMATION, buffer.as_mut_ptr().cast(), size as u32, &mut needed) };
        match status {
            0 => return Ok(unsafe { walk(buffer.as_ptr().cast()) }),
            TOO_SMALL if size < 256 << 20 => {
                size = (needed as usize + (256 << 10)).next_multiple_of(4096).max(size + 4096);
                buffer = Vec::new();
            }
            code => return Err(Error::Refused(format!("Windows wouldn't list the processes ({code:#x})"))),
        }
    }
}

/// The parts of SYSTEM_PROCESS_INFORMATION on 64-bit Windows, by their place in it. Microsoft documents only some of them.
unsafe fn walk(first: *const u8) -> Raw {
    unsafe {
        let mut raw = Raw { processes: Vec::with_capacity(512), idle: 0, interrupts: interrupts() };
        let mut at = first;
        loop {
            let u32_at = |o: usize| at.add(o).cast::<u32>().read_unaligned();
            let u64_at = |o: usize| at.add(o).cast::<u64>().read_unaligned();
            let id = u64_at(0x50) as u32;
            let cpu = u64_at(0x28) + u64_at(0x30);
            if id == 0 {
                raw.idle = cpu;
            } else {
                let (length, text) = (at.add(0x38).cast::<u16>().read_unaligned() as usize / 2, u64_at(0x40) as *const u16);
                let name = if text.is_null() { String::new() } else { String::from_utf16_lossy(std::slice::from_raw_parts(text, length)) };
                raw.processes.push(RawProcess {
                    key: Key { id, born: u64_at(0x20) as i64 },
                    parent: u64_at(0x58) as u32,
                    name,
                    cpu,
                    memory: u64_at(0x08),
                    io: u64_at(0xE8) + u64_at(0xF0),
                    threads: u32_at(0x04),
                    handles: u32_at(0x60),
                    session: u32_at(0x64),
                });
            }
            match u32_at(0) {
                0 => return raw,
                next => at = at.add(next as usize),
            }
        }
    }
}

fn interrupts() -> u64 {
    const PROCESSOR_TIMES: i32 = 8;
    // For each thread: idle, kernel, user, deferred calls, interrupts, and a count.
    let mut times = [[0u64; 6]; 256];
    let mut got = 0;
    let size = (size_of_val(&times) as u32).min(threads() * 48);
    let good = unsafe { NtQuerySystemInformation(PROCESSOR_TIMES, times.as_mut_ptr().cast(), size, &mut got) } == 0;
    times.iter().take(if good { got as usize / 48 } else { 0 }).map(|t| t[3] + t[4]).sum()
}

/// Where a process's program is, even for the ones that can't be opened. Windows' own parts with no file have none.
pub fn program(id: u32, drives: &[(String, String)]) -> Option<String> {
    #[repr(C)]
    struct Ask {
        id: usize,
        length: u16,
        room: u16,
        text: *mut u16,
    }
    let mut text = [0u16; 1024];
    let mut ask = Ask { id: id as usize, length: 0, room: (text.len() * 2) as u16, text: text.as_mut_ptr() };
    let status = unsafe { NtQuerySystemInformation(PROCESS_ID_INFORMATION, (&raw mut ask).cast(), size_of::<Ask>() as u32, null_mut()) };
    let path = (status == 0).then(|| String::from_utf16_lossy(&text[..ask.length as usize / 2]))?;
    // Windows answers with the drive's inner name, such as \Device\HarddiskVolume3.
    let here = drives.iter().find_map(|(inner, letter)| Some(format!("{letter}{}", path.strip_prefix(inner.as_str()).filter(|r| r.starts_with('\\'))?)));
    (!path.is_empty()).then(|| here.unwrap_or(path))
}

/// The same, for exactly this process. None when it has ended, even if another has its number now.
pub fn program_of(key: Key, drives: &[(String, String)]) -> Option<String> {
    let path = program(key.id, drives)?;
    // Asked afterwards, because the number can't have been somebody else's while this one was still running.
    processes().ok()?.processes.iter().any(|p| p.key == key).then_some(path)
}

/// Each drive's inner name, and its letter.
pub fn drives() -> Vec<(String, String)> {
    let mut found = Vec::new();
    for letter in letters() {
        let mut inner = [0u16; 512];
        if unsafe { QueryDosDeviceW(wide(&letter).as_ptr(), inner.as_mut_ptr(), inner.len() as u32) } > 0 {
            let end = inner.iter().position(|c| *c == 0).unwrap_or(0);
            found.push((String::from_utf16_lossy(&inner[..end]), letter));
        }
    }
    found
}

fn letters() -> impl Iterator<Item = String> {
    let there = unsafe { GetLogicalDrives() };
    (0..26u8).filter(move |i| there & 1 << i != 0).map(|i| format!("{}:", (b'A' + i) as char))
}

pub struct Memory {
    pub total: u64,
    pub used: u64,
    pub promised: u64,
    pub promise_limit: u64,
    /// What Windows itself and the drivers hold.
    pub core: u64,
    /// Files that are open, kept in memory so they don't have to be read again.
    pub files: u64,
}

/// What Windows and its drivers hold right now, and what it keeps of open files, in pages. Windows' own performance
/// counters show the same figures. Where they are isn't promised, so the pool has to match the documented one.
fn kernel(pool: usize) -> Option<(usize, usize)> {
    const PERFORMANCE: i32 = 2;
    let (mut all, mut got) = ([0u32; 256], 0u32);
    let status = unsafe { NtQuerySystemInformation(PERFORMANCE, all.as_mut_ptr().cast(), size_of_val(&all) as u32, &mut got) };
    let at = |byte: usize| all[byte / 4] as usize;
    let (unpaged, code, files, paged, drivers) = (at(116), at(140), at(164), at(168), at(172));
    (status == 0 && got >= 176 && unpaged.abs_diff(pool) <= pool / 10).then_some((unpaged + code + paged + drivers, files))
}

pub fn memory() -> Result<Memory> {
    unsafe {
        let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..zeroed() };
        if GlobalMemoryStatusEx(&mut m) == 0 {
            return Err(failed("reading the memory total"));
        }
        let size = size_of::<PERFORMANCE_INFORMATION>() as u32;
        let mut p = PERFORMANCE_INFORMATION { cb: size, ..zeroed() };
        if GetPerformanceInfo(&mut p, size) == 0 {
            return Err(failed("reading the memory Windows itself uses"));
        }
        let pages = |n: usize| (n * p.PageSize) as u64;
        let (core, files) = kernel(p.KernelNonpaged).unwrap_or((p.KernelTotal, 0));
        Ok(Memory {
            total: m.ullTotalPhys,
            used: m.ullTotalPhys - m.ullAvailPhys,
            promised: pages(p.CommitTotal),
            promise_limit: pages(p.CommitLimit),
            core: pages(core),
            files: pages(files),
        })
    }
}

/// How many threads the processor has.
pub fn threads() -> u32 {
    let mut info = unsafe { zeroed() };
    unsafe { GetNativeSystemInfo(&mut info) };
    info.dwNumberOfProcessors.max(1)
}

const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
/// Windows counts from 1601, in ten millionths of a second.
const UNTIL_1970: i64 = 116_444_736_000_000_000;

/// The clock on the wall at this moment, in Windows' own counting.
fn local(time: i64) -> SYSTEMTIME {
    let utc = FILETIME { dwLowDateTime: time as u32, dwHighDateTime: (time >> 32) as u32 };
    unsafe {
        let (mut plain, mut here) = (zeroed(), zeroed());
        FileTimeToSystemTime(&utc, &mut plain);
        SystemTimeToTzSpecificLocalTime(null(), &plain, &mut here);
        here
    }
}

/// `04:12`, for a number of seconds since 1970.
pub fn clock(seconds: u64) -> String {
    let t = local(seconds as i64 * 10_000_000 + UNTIL_1970);
    format!("{:02}:{:02}", t.wHour, t.wMinute)
}

/// Local time for the queue, with a date when it crosses midnight.
pub fn job_time(seconds: u64) -> String {
    opened(seconds as i64 * 10_000_000 + UNTIL_1970, false)
}

/// `Today, 22:00`, `Friday, 00:30`, or `Wed 30 Dec, 09:00`, for something that hasn't started. Both are seconds since 1970.
pub fn coming(at: u64, now: u64) -> String {
    let time = |s: u64| local(s as i64 * 10_000_000 + UNTIL_1970);
    let day = |t: &SYSTEMTIME| (t.wYear, t.wMonth, t.wDay);
    let (t, today) = (time(at), time(now));
    // Compare local calendar days at noon. A clock change can make them 23 or 25 hours long.
    let next_week = || (1..=7).any(|n| day(&t) == day(&time(now + (12 + 24 * n - u64::from(today.wHour)) * 3600)));
    let clock = format!("{:02}:{:02}", t.wHour, t.wMinute);
    if at <= now {
        "Due now".into()
    } else if day(&t) == day(&today) {
        format!("Today, {clock}")
    } else if next_week() {
        format!("{}, {clock}", DAYS[t.wDayOfWeek as usize % 7])
    } else {
        format!("{} {} {}, {clock}", &DAYS[t.wDayOfWeek as usize % 7][..3], t.wDay, MONTHS[(t.wMonth as usize).clamp(1, 12) - 1])
    }
}

/// `Friday 25 Dec, 04:12`, for when a process started.
pub fn when(born: i64) -> String {
    let t = local(born);
    format!("{} {} {}, {:02}:{:02}", DAYS[t.wDayOfWeek as usize % 7], t.wDay, MONTHS[(t.wMonth as usize).clamp(1, 12) - 1], t.wHour, t.wMinute)
}

/// `10:41` for a process that started today, `10:41:07` with the seconds, and `27 Dec, 10:41` for an earlier day.
pub fn opened(born: i64, seconds: bool) -> String {
    let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs() as i64) * 10_000_000 + UNTIL_1970;
    let (t, today) = (local(born), local(now));
    let day = |t: &SYSTEMTIME| (t.wYear, t.wMonth, t.wDay);
    let mut text = if day(&t) == day(&today) { String::new() } else { format!("{} {}, ", t.wDay, MONTHS[(t.wMonth as usize).clamp(1, 12) - 1]) };
    text += &format!("{:02}:{:02}", t.wHour, t.wMinute);
    if seconds {
        text += &format!(":{:02}", t.wSecond);
    }
    text
}

#[derive(Debug, Clone, PartialEq)]
pub struct Drive {
    /// `C:`
    pub letter: String,
    pub size: u64,
    pub free: u64,
}

/// The drives inside this PC.
pub fn space() -> Vec<Drive> {
    #[cfg(not(feature = "released"))]
    if crate::fake::on() {
        return vec![Drive { letter: "T:".into(), size: 512 << 30, free: 412 << 30 }];
    }
    let fixed = letters().filter(|l| unsafe { GetDriveTypeW(wide(&format!("{l}\\")).as_ptr()) } == DRIVE_FIXED);
    fixed
        .filter_map(|letter| {
            let (mut free, mut size) = (0, 0);
            let read = unsafe { GetDiskFreeSpaceExW(wide(&format!("{letter}\\")).as_ptr(), null_mut(), &mut size, &mut free) } != 0;
            read.then_some(Drive { letter, size, free })
        })
        .collect()
}

/// Bytes the whole PC has received and sent since the network came up. Real adapters only, so what goes through a VPN
/// counts once.
pub fn network() -> Option<(u64, u64)> {
    #[cfg(not(feature = "released"))]
    if crate::fake::on() { return Some((0, 0)); }
    unsafe {
        let mut table: *mut MIB_IF_TABLE2 = null_mut();
        if GetIfTable2(&mut table) != 0 || table.is_null() {
            return None;
        }
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        // The first bit is "a real adapter", and the second is "a filter on one", which would count it again.
        let real = rows.iter().filter(|r| r.InterfaceAndOperStatusFlags._bitfield & 0b11 == 0b01);
        let sums = real.fold((0, 0), |(down, up), r| (down + r.InOctets, up + r.OutOctets));
        FreeMibTable(table as *const c_void);
        Some(sums)
    }
}

/// The services that are running and the process each one is in, by the names Windows' own Services window gives them.
pub fn services() -> HashMap<u32, Vec<String>> {
    use windows_sys::Win32::System::Services::*;
    let mut found: HashMap<u32, Vec<String>> = HashMap::new();
    unsafe {
        let manager = OpenSCManagerW(null(), null(), SC_MANAGER_ENUMERATE_SERVICE);
        if manager.is_null() {
            return found;
        }
        // 256 KB is the most Windows gives at once. Whatever didn't fit is asked for again, from where it stopped.
        let (mut data, mut from) = (vec![0u64; 32 << 10], 0u32);
        loop {
            let (mut more, mut count) = (0u32, 0u32);
            let room = size_of_val(&data[..]) as u32;
            let done = EnumServicesStatusExW(manager, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_ACTIVE, data.as_mut_ptr().cast(), room, &mut more, &mut count, &mut from, null()) != 0;
            for s in std::slice::from_raw_parts(data.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(), count as usize) {
                let length = (0..).take_while(|&i| *s.lpDisplayName.add(i) != 0).count();
                let name = String::from_utf16_lossy(std::slice::from_raw_parts(s.lpDisplayName, length));
                let name = plain_service(&name);
                // "Power" or "CoreMessaging" alone doesn't say what it does, and Windows has a sentence for it.
                let does = if name.contains(' ') { None } else { what_it_does(manager, s.lpServiceName).filter(|d| d != name) };
                found.entry(s.ServiceStatusProcess.dwProcessId).or_default().push(does.map_or_else(|| name.into(), |d| format!("{name}: {d}")));
            }
            if done || count == 0 {
                break;
            }
        }
        CloseServiceHandle(manager);
    }
    found
}

/// The first sentence of what Windows says about a service.
unsafe fn what_it_does(manager: *mut c_void, service: *const u16) -> Option<String> {
    use windows_sys::Win32::System::Services::*;
    unsafe {
        let service = OpenServiceW(manager, service, SERVICE_QUERY_CONFIG);
        if service.is_null() {
            return None;
        }
        let (mut data, mut need) = (vec![0u64; 1 << 10], 0u32); // 8 KB is the most there can be
        let good = QueryServiceConfig2W(service, SERVICE_CONFIG_DESCRIPTION, data.as_mut_ptr().cast(), size_of_val(&data[..]) as u32, &mut need) != 0;
        CloseServiceHandle(service);
        let text = (*data.as_ptr().cast::<SERVICE_DESCRIPTIONW>()).lpDescription;
        if !good || text.is_null() {
            return None;
        }
        let length = (0..).take_while(|&i| *text.add(i) != 0).count();
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
        let first = text.lines().next()?.split(". ").next()?.trim().trim_end_matches('.');
        (!first.is_empty()).then(|| first.to_string())
    }
}

/// Each person signed in has some of their own, and Windows puts a number after those: `Clipboard User Service_6ab12`.
fn plain_service(name: &str) -> &str {
    match name.rsplit_once('_') {
        Some((plain, n)) if n.len() >= 4 && n.bytes().all(|b| b.is_ascii_hexdigit()) => plain,
        _ => name,
    }
}

#[test]
fn a_service_of_his_own_loses_its_number() {
    assert_eq!(plain_service("Clipboard User Service_6ab12"), "Clipboard User Service");
    assert_eq!(plain_service("Windows Audio"), "Windows Audio");
    assert_eq!(plain_service("Made_Up"), "Made_Up");
}

/// What a program's file says about itself.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct About {
    pub product: String,
    pub description: String,
    pub company: String,
}

pub fn about(path: &str) -> About {
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    let file = wide(path);
    unsafe {
        let size = GetFileVersionInfoSizeW(file.as_ptr(), null_mut());
        let mut data = vec![0u8; size as usize];
        if size == 0 || GetFileVersionInfoW(file.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return About::default();
        }
        let ask = |what: &str| {
            let (mut found, mut length) = (null::<u16>() as *mut c_void, 0u32);
            let good = VerQueryValueW(data.as_ptr().cast(), wide(what).as_ptr(), &mut found, &mut length) != 0;
            (good && length > 0 && !found.is_null()).then_some((found.cast::<u16>(), length as usize))
        };
        let language = ask("\\VarFileInfo\\Translation").map_or((0x0409, 0x04B0), |(p, _)| (*p, *p.add(1)));
        let text = |key: &str| {
            let found = ask(&format!("\\StringFileInfo\\{:04x}{:04x}\\{key}", language.0, language.1));
            let text = found.map(|(p, n)| String::from_utf16_lossy(std::slice::from_raw_parts(p, n))).unwrap_or_default();
            text.trim_matches(['\0', ' ']).to_string()
        };
        About { product: text("ProductName"), description: text("FileDescription"), company: text("CompanyName") }
    }
}

/// The requesting view owns the helper. Dropping a receiver alone would leave the
/// process running until the deadline, or indefinitely if Rocker exits first.
pub struct Answer {
    pub output: Receiver<String>,
    child: Arc<Mutex<Child>>,
}

impl Drop for Answer {
    fn drop(&mut self) {
        let mut child = self.child.lock().unwrap();
        if matches!(child.try_wait(), Ok(None)) {
            let _ = child.kill();
        }
    }
}

/// What a small program prints, once it's finished. It has no window, and nobody waits here for it. One that's stuck is
/// stopped after a few seconds, and then there's no answer.
pub fn answer(program: &str, words: &[&str]) -> Option<Answer> {
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
    let mut c = Command::new(program);
    c.args(words).creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = c.spawn().ok()?;
    let out = child.stdout.take()?;
    let (send, receiver) = channel();
    let child = Arc::new(Mutex::new(child));
    let answer = Answer { output: receiver, child: Arc::clone(&child) };
    // Drain stdout while the helper runs. A complete JSON object can still be
    // followed by an error exit, or the helper can close stdout and then hang.
    let (pipe, output) = channel();
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    std::thread::spawn(move || {
        let mut text = Vec::new();
        // Both users expect a small report. A broken helper can write much
        // faster than its timeout, so reject oversized output as a whole.
        const LIMIT: u64 = 8 * 1024 * 1024;
        if out.take(LIMIT + 1).read_to_end(&mut text).is_ok_and(|n| n <= LIMIT as usize) {
            let _ = pipe.send(text);
        }
    });
    std::thread::spawn(move || {
        let remaining = || deadline.saturating_duration_since(std::time::Instant::now());
        // SAFETY: this Arc keeps the same Child and handle alive across the wait.
        // Leave the lock free so closing the page can stop the helper immediately.
        let handle = child.lock().unwrap().as_raw_handle();
        let status = unsafe { WaitForSingleObject(handle, remaining().as_millis() as u32) };
        if status != WAIT_OBJECT_0 {
            let mut child = child.lock().unwrap();
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        let success = child.lock().unwrap().wait().is_ok_and(|status| status.success());
        if success && let Ok(bytes) = output.recv_timeout(remaining()) {
            let _ = send.send(String::from_utf8_lossy(&bytes).into_owned());
        }
    });
    Some(answer)
}
