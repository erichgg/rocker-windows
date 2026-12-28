//! Priority adjustments are confined to verified Windows batch utilities. No process watcher is started.

use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use desk_control::pc::{Key, read::{RawProcess, wide}};
use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, ProcessIoPriority};
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::Security::{EqualSid, GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenUser};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use crate::priority_rules::{self, Rules};

pub struct Follow {
    home: PathBuf,
    rules: Rules,
    system: String,
    since: i64,
    active: Vec<Adjustment>,
}

pub fn stamp() -> i64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    116_444_736_000_000_000 + (elapsed.as_nanos() / 100) as i64
}

impl Follow {
    pub fn start(home: &Path) -> Result<Option<Self>, String> {
        if desk_control::fake::on() {
            return Ok(None);
        }
        let rules = Rules::load(home)?;
        let Some(system) = priority_rules::system_dir().filter(|_| rules.programs.iter().any(|r| r.enabled)) else {
            return Ok(None);
        };
        Ok(Some(Self { home: home.to_owned(), rules, system, since: stamp(), active: Vec::new() }))
    }

    pub fn observed(&mut self, processes: &[RawProcess], sampled: i64, log: &desk_control::log::Log) {
        // Revisit only our own changes on the existing minute tick. A PID alone never proves ownership.
        let rules = (!self.active.is_empty()).then(|| Rules::load(&self.home).ok()).flatten();
        self.active.retain(|change| {
            let selected = rules.as_ref().is_some_and(|r| r.programs.iter().any(|p| p.enabled && p.matches(&change.path)));
            change.review(selected, log)
        });
        let after = std::mem::replace(&mut self.since, sampled);
        let Some(session) = session(std::process::id()).filter(|s| *s != 0) else { return };
        for candidate in processes {
            if candidate.key.born <= after || candidate.session != session
                || self.active.iter().any(|change| change.key == candidate.key)
                || !priority_rules::UTILITIES.iter().any(|n| candidate.name.eq_ignore_ascii_case(n))
                || processes.iter().any(|p| p.parent == candidate.key.id && p.key.born > candidate.key.born)
            {
                continue;
            }
            let Some(parent) = parent_of(processes, candidate) else { continue };
            if !scheduler(parent, &self.system) {
                continue;
            }
            let Some(process) = Hold::open(candidate.key, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION) else { continue };
            let Some(path) = image(process.0) else { continue };
            if !priority_rules::supported(&path, &self.system) || !self.rules.programs.iter().any(|rule| rule.enabled && rule.matches(&path)) {
                continue;
            }
            let Ok(_editing) = desk_control::session::Lock::take("priority-rules") else { continue };
            let proof = Proof {
                selected: Rules::load(&self.home).is_ok_and(|rules| rules.programs.iter().any(|r| r.enabled && r.matches(&path))),
                same_user: same_user(process.0),
                outside_job: outside_job(process.0),
                detached: detached(process.0),
                no_window: without_window(candidate.key.id),
            };
            if !proof.permits() {
                continue;
            }
            match adjust(process.0, None) {
                Ok(before) if before != before.lowered() => self.active.push(Adjustment { key: candidate.key, path, before }),
                Ok(_) => {}
                Err(e) => log.line(&format!("FAILED background priority for {}: {e}", candidate.name)),
            }
        }
    }
}

impl Drop for Follow {
    fn drop(&mut self) {
        // A rule reload replaces Follow. Also release our changes on an orderly tray exit.
        if !self.active.is_empty() {
            let log = desk_control::log::Log::new(&self.home);
            for change in self.active.drain(..) {
                change.review(false, &log);
            }
        }
    }
}

struct Adjustment {
    key: Key,
    path: String,
    before: Priorities,
}

impl Adjustment {
    fn review(&self, selected: bool, log: &desk_control::log::Log) -> bool {
        let Some(process) = Hold::open(self.key, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_INFORMATION) else { return false };
        if !image(process.0).is_some_and(|p| p.eq_ignore_ascii_case(&self.path)) || !same_user(process.0)
            || outside_job(process.0) != Some(true)
        {
            return false;
        }
        if selected && detached(process.0) == Some(true) && without_window(self.key.id) {
            return true;
        }
        if let Err(e) = adjust(process.0, Some(self.before)) {
            log.line(&format!("FAILED restoring background priority: {e}"));
        }
        false
    }
}

#[derive(Clone, Copy)]
struct Proof {
    selected: bool,
    same_user: bool,
    outside_job: Option<bool>,
    detached: Option<bool>,
    no_window: bool,
}

impl Proof {
    fn permits(self) -> bool {
        self.selected && self.same_user && self.outside_job == Some(true) && self.detached == Some(true) && self.no_window
    }
}

fn parent_of<'a>(processes: &'a [RawProcess], child: &RawProcess) -> Option<&'a RawProcess> {
    processes.iter().find(|p| p.key.id == child.parent && p.key.born > 0 && p.key.born < child.key.born)
}

struct Hold(HANDLE);

impl Hold {
    fn open(key: Key, access: u32) -> Option<Self> {
        // SAFETY: the returned handle belongs to this call and is closed by Hold.
        let handle = Self(unsafe { OpenProcess(access, 0, key.id) });
        if handle.0.is_null() {
            return None;
        }
        let mut times = [FILETIME::default(); 4];
        // SAFETY: Windows writes four distinct FILETIMEs and the handle remains owned throughout.
        let [created, exited, kernel, user] = &mut times;
        let found = unsafe { GetProcessTimes(handle.0, created, exited, kernel, user) } != 0;
        let filetime = |t: &FILETIME| ((t.dwHighDateTime as i64) << 32) | t.dwLowDateTime as i64;
        (found && filetime(created) == key.born && filetime(exited) == 0).then_some(handle)
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: each handle in a Hold is owned and closed once.
            unsafe { CloseHandle(self.0) };
        }
    }
}

fn image(process: HANDLE) -> Option<String> {
    let mut path = [0u16; 520];
    let mut size = path.len() as u32;
    // SAFETY: the capacity is supplied in UTF-16 units and the handle is live.
    let ok = unsafe { QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut size) } != 0;
    (ok && size > 0 && (size as usize) < path.len()).then(|| String::from_utf16(&path[..size as usize]).ok()).flatten()
}

fn scheduler(parent: &RawProcess, system: &str) -> bool {
    let Some(process) = Hold::open(parent.key, PROCESS_QUERY_LIMITED_INFORMATION) else { return false };
    if outside_job(process.0) != Some(true) {
        return false;
    }
    let Some(path) = image(process.0) else { return false };
    path.eq_ignore_ascii_case(&format!("{system}\\taskeng.exe"))
        || parent.session == 0 && path.eq_ignore_ascii_case(&format!("{system}\\svchost.exe"))
            && command_line(process.0).is_some_and(|line| schedule_host(&line))
}

fn schedule_host(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    let parts = lower.split_ascii_whitespace().collect::<Vec<_>>();
    parts.len() >= 6 && parts[parts.len() - 5..] == ["-k", "netsvcs", "-p", "-s", "schedule"]
}

fn command_line(process: HANDLE) -> Option<String> {
    use windows_sys::Win32::Foundation::UNICODE_STRING;
    const COMMAND_LINE: i32 = 60;
    let mut bytes = [0usize; 256];
    let mut returned = 0;
    // SAFETY: Windows writes the header and command line into this aligned local buffer.
    let status = unsafe {
        NtQueryInformationProcess(process, COMMAND_LINE, bytes.as_mut_ptr().cast(), size_of_val(&bytes) as u32, &mut returned)
    };
    if status != 0 || (returned as usize) < size_of::<UNICODE_STRING>() || returned as usize > size_of_val(&bytes) {
        return None;
    }
    // SAFETY: success and the returned size establish a complete, aligned UNICODE_STRING.
    let line = unsafe { &*bytes.as_ptr().cast::<UNICODE_STRING>() };
    let first = bytes.as_ptr() as usize;
    let at = line.Buffer as usize;
    let len = line.Length as usize;
    let end = at.checked_add(len)?;
    if at < first + size_of::<UNICODE_STRING>() || end > first + returned as usize || at % 2 != 0 || len % 2 != 0 {
        return None;
    }
    // SAFETY: the string's pointer, bounds and UTF-16 alignment were all checked within bytes.
    String::from_utf16(unsafe { std::slice::from_raw_parts(line.Buffer, len / 2) }).ok()
}

fn outside_job(process: HANDLE) -> Option<bool> {
    type Api = unsafe extern "system" fn(HANDLE, HANDLE, *mut i32) -> i32;
    static API: OnceLock<Option<Api>> = OnceLock::new();
    let call = (*API.get_or_init(|| desk_control::place::from_windows("kernel32.dll", c"IsProcessInJob").map(|address| {
        // SAFETY: the name above resolves this Win32 signature.
        unsafe { std::mem::transmute::<_, Api>(address) }
    })))?;
    let mut in_job = 0;
    // SAFETY: a null job handle means any job; Windows writes one BOOL.
    (unsafe { call(process, null_mut(), &mut in_job) } != 0).then_some(in_job == 0)
}

fn session(pid: u32) -> Option<u32> {
    let mut session = 0;
    // SAFETY: Windows fills one integer.
    (unsafe { ProcessIdToSessionId(pid, &mut session) } != 0).then_some(session)
}

fn token(process: HANDLE) -> Option<Hold> {
    let mut token = null_mut();
    // SAFETY: the handle returned by Windows is owned locally until Hold drops it.
    (unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } != 0).then_some(Hold(token))
}

fn unelevated(token: &Hold) -> bool {
    let mut data = TOKEN_ELEVATION::default();
    let mut got = 0;
    // SAFETY: this supplies the matching structure and byte length for TokenElevation.
    let ok = unsafe { GetTokenInformation(token.0, TokenElevation, (&mut data as *mut TOKEN_ELEVATION).cast(), size_of::<TOKEN_ELEVATION>() as u32, &mut got) };
    ok != 0 && data.TokenIsElevated == 0
}

fn same_user(process: HANDLE) -> bool {
    // SAFETY: the current process pseudo-handle is valid for the lifetime of the call.
    let Some(ours) = token(unsafe { GetCurrentProcess() }) else { return false };
    let Some(theirs) = token(process) else { return false };
    let mut a = [0usize; 32];
    let mut b = [0usize; 32];
    if !unelevated(&ours) || !unelevated(&theirs) {
        return false;
    }
    let user = |token: &Hold, out: &mut [usize; 32]| {
        let mut got = 0;
        // SAFETY: the aligned output is large enough for TOKEN_USER and a Windows SID.
        unsafe { GetTokenInformation(token.0, TokenUser, out.as_mut_ptr().cast(), size_of_val(out) as u32, &mut got) != 0 }
    };
    // SAFETY: both buffers remain in place until EqualSid returns and Win32 returned success for each.
    user(&ours, &mut a) && user(&theirs, &mut b) && unsafe {
        let a = &*a.as_ptr().cast::<TOKEN_USER>();
        let b = &*b.as_ptr().cast::<TOKEN_USER>();
        EqualSid(a.User.Sid, b.User.Sid) != 0
    }
}

fn detached(process: HANDLE) -> Option<bool> {
    const CONSOLE_HOST: i32 = 49;
    let mut host = 0usize;
    let mut got = 0;
    // SAFETY: this query returns the console host and its flag bits in one pointer-sized value.
    let ok = unsafe { NtQueryInformationProcess(process, CONSOLE_HOST, (&mut host as *mut usize).cast(), size_of::<usize>() as u32, &mut got) };
    (ok == 0 && got as usize == size_of::<usize>()).then_some(host == 0)
}

fn without_window(pid: u32) -> bool {
    if desk_tools::apps::open_now::any_window(&[pid]) {
        return false;
    }
    let mut owner = 0;
    // SAFETY: the foreground handle is borrowed. A focus transition or unknown owner blocks admission.
    unsafe {
        let window = GetForegroundWindow();
        !window.is_null() && GetWindowThreadProcessId(window, &mut owner) != 0 && owner != 0 && owner != pid
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Priorities {
    cpu: u32,
    disk: u32,
    memory: u32,
}

impl Priorities {
    fn lowered(self) -> Self {
        Self {
            cpu: if self.cpu == NORMAL_PRIORITY_CLASS { BELOW_NORMAL_PRIORITY_CLASS } else { self.cpu },
            disk: self.disk.min(1),
            memory: self.memory.min(MEMORY_PRIORITY_LOW),
        }
    }
}

// Restore only an unchanged set of values we applied. Another controller takes precedence.
fn adjust(process: HANDLE, restore: Option<Priorities>) -> Result<Priorities, &'static str> {
    type Set = unsafe extern "system" fn(HANDLE, i32, *const u32, u32) -> i32;
    static API: OnceLock<Option<Set>> = OnceLock::new();
    let Some(set_io) = *API.get_or_init(|| desk_control::place::from_windows("ntdll.dll", c"NtSetInformationProcess").map(|address| {
        // SAFETY: this export takes the ProcessIoPriority class and one u32 for its value.
        unsafe { std::mem::transmute::<_, Set>(address) }
    })) else {
        return Err("disk priority isn’t available");
    };
    let n = size_of::<u32>() as u32;
    let mut disk = 0u32;
    let mut memory = MEMORY_PRIORITY_INFORMATION::default();
    // SAFETY: each query supplies the correct buffer and size for its information class.
    let (io_status, mem_ok, cpu) = unsafe {
        (NtQueryInformationProcess(process, ProcessIoPriority, (&mut disk as *mut u32).cast(), n, null_mut()),
         GetProcessInformation(process, ProcessMemoryPriority, (&mut memory as *mut MEMORY_PRIORITY_INFORMATION).cast(), size_of_val(&memory) as u32),
         GetPriorityClass(process))
    };
    if io_status != 0 || mem_ok == 0 || !matches!(cpu, IDLE_PRIORITY_CLASS | BELOW_NORMAL_PRIORITY_CLASS | NORMAL_PRIORITY_CLASS) {
        return Err("the current priority couldn’t be verified or was changed by another program");
    }
    let mem = |value| {
        let mut info = MEMORY_PRIORITY_INFORMATION { MemoryPriority: value };
        // SAFETY: the live handle and working buffer are only used within this call.
        unsafe { SetProcessInformation(process, ProcessMemoryPriority, (&mut info as *mut MEMORY_PRIORITY_INFORMATION).cast(), size_of_val(&info) as u32) != 0 }
    };
    let io = |value| {
        // SAFETY: the live handle and a u32 contain the buffer expected by ProcessIoPriority.
        unsafe { set_io(process, ProcessIoPriority, &value, n) == 0 }
    };
    let current = Priorities { cpu, disk, memory: memory.MemoryPriority };
    if outside_job(process) != Some(true) {
        return Err("job ownership changed or could not be verified");
    }
    if let Some(before) = restore {
        if current != before.lowered() {
            return Err("another program changed priority");
        }
        // SAFETY: the handle passed identity, ownership and priority checks. Only undo fields we changed.
        let cpu_ok = cpu == before.cpu || unsafe { SetPriorityClass(process, before.cpu) } != 0;
        let mem_ok = current.memory == before.memory || mem(before.memory);
        let disk_ok = disk == before.disk || io(before.disk);
        return if cpu_ok && mem_ok && disk_ok { Ok(current) } else { Err("Windows refused to restore the original settings") };
    }
    let disk_changed = disk > 1;
    let mem_changed = memory.MemoryPriority > MEMORY_PRIORITY_LOW;
    if disk_changed && !io(1) {
        return Err("Windows refused low disk priority");
    }
    if mem_changed && !mem(MEMORY_PRIORITY_LOW) {
        let restored = !disk_changed || io(disk);
        return Err(if restored { "Windows refused low memory priority" } else { "Windows refused low memory priority and could not restore disk priority" });
    }
    // SAFETY: only the verified target is affected. A process already below normal is never raised.
    if cpu == NORMAL_PRIORITY_CLASS && unsafe { SetPriorityClass(process, BELOW_NORMAL_PRIORITY_CLASS) } == 0 {
        let ram_ok = !mem_changed || mem(memory.MemoryPriority);
        let disk_ok = !disk_changed || io(disk);
        return Err(if ram_ok && disk_ok { "Windows refused below-normal processor priority" } else { "Windows refused processor priority and could not restore the original settings" });
    }
    Ok(current)
}

/// Recognize direct starts by the scheduler and ordinary Windows shells. Every unrecognized
/// ancestor is left alone, including T3, services, and processes started inside the queue.
fn explicit_origin(system: &str) -> bool {
    let Ok(raw) = desk_control::pc::read::processes() else { return false };
    let Some(mut child) = raw.processes.iter().find(|p| p.key.id == std::process::id()) else { return false };
    let Some(windows) = Path::new(system).parent().and_then(Path::to_str) else { return false };
    let terminals = [format!("{system}\\cmd.exe"), format!("{system}\\WindowsPowerShell\\v1.0\\powershell.exe")];
    for _ in 0..12 {
        let Some(parent) = parent_of(&raw.processes, child) else { return false };
        if scheduler(parent, system) {
            return true;
        }
        let Some(check) = Hold::open(parent.key, PROCESS_QUERY_LIMITED_INFORMATION) else { return false };
        let Some(path) = image(check.0).filter(|_| outside_job(check.0) == Some(true)) else { return false };
        if path.eq_ignore_ascii_case(&format!("{windows}\\explorer.exe")) {
            return true;
        }
        if !terminals.iter().any(|terminal| path.eq_ignore_ascii_case(terminal)) {
            return false;
        }
        child = parent;
    }
    false
}

/// Restrict the explicit launcher to Sort with named files. Both arguments become data to Sort.
fn sort_command(path: &str, words: &[String]) -> Result<Vec<u16>, String> {
    let [input, option, output] = words else {
        return Err("Supply an input file followed by /o and an output file.".into());
    };
    if !option.eq_ignore_ascii_case("/o") || ![input, output].iter().all(|p| priority_rules::local_path(p) && !p.ends_with(['\\', '/']))
        || input.eq_ignore_ascii_case(output)
    {
        return Err("Sort needs two different absolute local file paths.".into());
    }
    let line = format!("\"{path}\" \"{input}\" /o \"{output}\"");
    if line.encode_utf16().count() >= 32_767 {
        return Err("The Sort command is too long.".into());
    }
    Ok(wide(&line))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Batch {
    Sort,
    Backup,
}

impl Batch {
    fn at(named: &str, system: &str) -> Option<Self> {
        if named.eq_ignore_ascii_case(&format!("{system}\\sort.exe")) { return Some(Self::Sort) }
        if named.eq_ignore_ascii_case(&format!("{system}\\robocopy.exe")) { return Some(Self::Backup) }
        None
    }

    pub fn success(self, code: u32) -> bool {
        match self {
            Self::Sort => code == 0,
            Self::Backup => code < 8,
        }
    }
}

fn backup_command(path: &str, source: &str, destination: &str) -> Result<Vec<u16>, String> {
    fn directories_overlap(x: &str, y: &str) -> bool {
        if x.eq_ignore_ascii_case(y) { return true }
        let x = x.trim_end_matches('\\').to_ascii_lowercase();
        let y = y.trim_end_matches('\\').to_ascii_lowercase();
        x.starts_with(&(y.clone() + "\\")) || y.starts_with(&(x + "\\"))
    }
    if directories_overlap(source, destination) {
        return Err("Choose two separate folders for the backup.".into());
    }
    let dir = |s: &str| if s.ends_with('\\') { format!("{s}\\") } else { s.to_owned() };
    // Copy expected files and subfolders. No mirroring, deletion, move, or junction traversal.
    let line = format!("\"{path}\" \"{}\" \"{}\" /E /XO /R:0 /W:0 /XJ /SL /NP", dir(source), dir(destination));
    if line.encode_utf16().count() >= 32_767 {
        return Err("The backup command is too long.".into());
    }
    Ok(wide(&line))
}

pub fn run(home: &Path, named: &str, words: &[String]) -> Result<(Batch, u32), String> {
    if desk_control::fake::on() {
        return Err("Test copies never start a live batch process.".into());
    }
    let Some(system) = priority_rules::system_dir() else { return Err("Windows didn’t give its system folder.".into()) };
    let Some(kind) = Batch::at(named, &system) else {
        return Err("Choose Windows Robocopy or Sort from its system folder.".into());
    };
    let path = priority_rules::program(named)?;
    let rules_guard = desk_control::session::Lock::take("priority-rules").map_err(|e| e.to_string())?;
    if Batch::at(&path, &system) != Some(kind)
        || !Rules::load(home)?.programs.iter().any(|r| r.enabled && r.matches(&path))
    {
        return Err("Enable the exact program file in Apps → Background priority first.".into());
    }
    let mut command = match kind {
        Batch::Sort => sort_command(&path, words)?,
        Batch::Backup => {
            let [source, destination] = words else { return Err("Supply a source folder and an existing backup folder.".into()) };
            let (source, destination) = (priority_rules::canonical_local(source)?, priority_rules::canonical_local(destination)?);
            if ![&source, &destination].iter().all(|p| Path::new(p).is_dir()) {
                return Err("The source and backup folders must exist.".into());
            }
            backup_command(&path, &source, &destination)?
        }
    };
    // SAFETY: the pseudo-handle represents this process; none of these checks changes it.
    let current = unsafe { GetCurrentProcess() };
    if session(std::process::id()).is_none_or(|s| s == 0) || !same_user(current)
        || outside_job(current) != Some(true) || !explicit_origin(&system)
    {
        return Err("Rocker couldn’t verify a Windows shell or scheduler outside jobs and services.".into());
    }
    let start = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut made = PROCESS_INFORMATION::default();
    let (app, folder) = (wide(&path), wide(&system));
    // SAFETY: the exact app and working folder are zero-terminated; the writable command line and both
    // structures stay alive. The child starts suspended, with no console or inherited handles.
    let created = unsafe {
        CreateProcessW(app.as_ptr(), command.as_mut_ptr(), null(), null(), 0,
            CREATE_SUSPENDED | CREATE_NO_WINDOW | NORMAL_PRIORITY_CLASS, null(), folder.as_ptr(), &start, &mut made)
    };
    if created == 0 {
        return Err(format!("Windows couldn’t start the batch utility: {}", std::io::Error::last_os_error()));
    }
    let (child, thread) = (Hold(made.hProcess), Hold(made.hThread));
    let ready = image(child.0).is_some_and(|actual| path.eq_ignore_ascii_case(&actual))
        && same_user(child.0) && outside_job(child.0) == Some(true);
    let applied = if ready { adjust(child.0, None) } else { Err("the new process did not pass the batch safety checks") };
    // SAFETY: only the suspended child we own reaches ResumeThread or TerminateProcess.
    if applied.is_err() || unsafe { ResumeThread(thread.0) } == u32::MAX {
        unsafe { TerminateProcess(child.0, 1) };
        return Err(applied.err().unwrap_or("Windows couldn’t resume the batch utility").into());
    }
    drop(rules_guard);
    drop(thread);
    let mut code = 0;
    // SAFETY: the child owns a live process handle and this call writes one exit code.
    if unsafe { WaitForSingleObject(child.0, INFINITE) } != WAIT_OBJECT_0 || unsafe { GetExitCodeProcess(child.0, &mut code) } == 0 {
        return Err("Windows didn’t return the batch result.".into());
    }
    Ok((kind, code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restoration_only_claims_the_priorities_we_set() {
        let original = Priorities { cpu: NORMAL_PRIORITY_CLASS, disk: 2, memory: 5 };
        let lowered = Priorities { cpu: BELOW_NORMAL_PRIORITY_CLASS, disk: 1, memory: MEMORY_PRIORITY_LOW };
        assert_eq!(original.lowered(), lowered);
        let idle = Priorities { cpu: IDLE_PRIORITY_CLASS, disk: 0, memory: 1 };
        assert_eq!(idle.lowered(), idle);
        assert_ne!(original.lowered(), Priorities { disk: 0, ..lowered });
    }

    #[test]
    fn cli_quotes_filenames_and_rejects_non_file_invocations() {
        let sort = r"C:\Windows\System32\sort.exe";
        let words = [r"C:\Demo\input data.txt", "/o", r"C:\Demo\sorted data.txt"].map(String::from);
        let line = sort_command(sort, &words).unwrap();
        assert_eq!(String::from_utf16_lossy(&line[..line.len() - 1]), r#""C:\Windows\System32\sort.exe" "C:\Demo\input data.txt" /o "C:\Demo\sorted data.txt""#);
        for words in [
            ["relative.txt", "/o", r"C:\Demo\sorted.txt"], [r"C:\Demo\input.txt", "/o", r"C:\Demo\input.txt"],
            [r"\\server\share\input.txt", "/o", r"C:\Demo\sorted.txt"], [r"C:\Demo\input.txt", "/?", r"C:\Demo\sorted.txt"],
        ] {
            assert!(sort_command(sort, &words.map(String::from)).is_err());
        }
    }

    #[test]
    fn backup_keeps_source_and_destination_separate_and_never_mirrors() {
        let file = r"C:\Windows\System32\robocopy.exe";
        let line = backup_command(file, r"C:\Demo data", r"B:\").unwrap();
        let line = String::from_utf16_lossy(&line[..line.len() - 1]);
        assert_eq!(line, r#""C:\Windows\System32\robocopy.exe" "C:\Demo data" "B:\\" /E /XO /R:0 /W:0 /XJ /SL /NP"#);
        assert!(backup_command(file, r"C:\Demo", r"c:\demo\backup").is_err());
        assert!(backup_command(file, r"C:\Demo\work", r"C:\Demo").is_err());
        assert!(backup_command(file, r"C:\Demo", r"C:\Demo-backup").is_ok());
        assert!(Batch::Backup.success(7));
        assert!(!Batch::Backup.success(8));
    }

    #[test]
    fn verified_backup_start_is_eligible_and_uncertainty_fails_closed() {
        let system = r"C:\Windows\System32";
        assert!(schedule_host(r"C:\Windows\System32\svchost.exe -k netsvcs -p -s Schedule"));
        assert!(!schedule_host(r"C:\Windows\System32\svchost.exe -k netsvcs -p"));
        assert!(priority_rules::supported(r"C:\Windows\System32\robocopy.exe", system));
        assert!(!priority_rules::supported(r"C:\Example\robocopy.exe", system));
        let verified = Proof { selected: true, same_user: true, outside_job: Some(true), detached: Some(true), no_window: true };
        assert!(verified.permits());
        for rejected in [
            Proof { selected: false, ..verified },
            Proof { same_user: false, ..verified },
            Proof { outside_job: Some(false), ..verified },
            Proof { outside_job: None, ..verified },
            Proof { detached: Some(false), ..verified },
            Proof { detached: None, ..verified },
            Proof { no_window: false, ..verified },
        ] {
            assert!(!rejected.permits());
        }
    }
}
