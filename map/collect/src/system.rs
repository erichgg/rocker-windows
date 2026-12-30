use super::*;
use std::io::Read as _;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::Instant;
use windows::Win32::{
    Foundation::*,
    Storage::FileSystem::GetDiskFreeSpaceExW,
    System::{ProcessStatus::*, Threading::*},
};
use windows::core::{HSTRING, w};

pub(super) struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: This wrapper owns one successfully opened handle.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub(super) fn lock(dir: &Path) -> io::Result<Handle> {
    let mut hash = DefaultHasher::new();
    dir.canonicalize()?
        .to_string_lossy()
        .to_lowercase()
        .hash(&mut hash);
    let name = HSTRING::from(format!("Local\\MapRefresh-{:x}", hash.finish()));
    // SAFETY: The name outlives the call. Exclusivity uses object existence, not recursive mutex ownership.
    unsafe {
        let held = Handle(CreateMutexW(None, false, &name).map_err(io::Error::other)?);
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(held)
    }
}

fn ticks(t: FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}
fn times(proc: HANDLE) -> Read<(u64, u64)> {
    let [mut born, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: Four independent FILETIME outputs. The caller holds the process handle.
    unsafe { GetProcessTimes(proc, &mut born, &mut end, &mut kernel, &mut user) }
        .map_err(|_| "process start time unavailable")?;
    Ok((ticks(born), ticks(kernel) + ticks(user)))
}

pub(super) fn matches_process(pid: u32, start: u64) -> bool {
    // A PID alone can be reused after the provider exits.
    let Ok(h) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return false;
    };
    let p = Handle(h);
    times(p.0).is_ok_and(|(born, _)| born == start)
}

/// When the T3 server now running started, or None if it isn't. T3 writes its process ID beside its data.
/// Its command line runs under the same program name, so the newest process with that name isn't proof.
pub(super) fn start() -> Read<Option<i64>> {
    let home = PathBuf::from(std::env::var_os("USERPROFILE").ok_or("no user folder")?);
    started(&home, "t3 code")
}
fn started(home: &Path, program: &str) -> Read<Option<i64>> {
    let Ok(record) = json_file(&home.join(".t3/userdata/server-runtime.json")) else {
        return Ok(None);
    };
    let pid = record["pid"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or("T3 start unavailable")?;
    // SAFETY: only the program's name and start time are asked for, and the handle closes at the end.
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return Ok(None);
        };
        let process = Handle(h);
        let mut name = [0u16; 1024];
        let mut len = name.len() as u32;
        QueryFullProcessImageNameW(
            process.0,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(name.as_mut_ptr()),
            &mut len,
        )
        .map_err(|_| "T3 start unavailable")?;
        let exe = String::from_utf16_lossy(&name[..len as usize]).to_lowercase();
        // The ID can belong to something else once T3 has closed.
        if !exe.rsplit('\\').next().is_some_and(|f| f.starts_with(program)) {
            return Ok(None);
        }
        Ok(Some((times(process.0)?.0 / 10000) as i64 - 11644473600000))
    }
}
#[test]
fn the_start_time_is_the_recorded_process_only() {
    let home = std::env::temp_dir().join(format!("pc-map-start-{}", std::process::id()));
    let at = home.join(".t3/userdata");
    fs::create_dir_all(&at).unwrap();
    let exe = std::env::current_exe().unwrap();
    let me = exe.file_name().unwrap().to_string_lossy().to_lowercase();
    let put = |pid: u32| {
        fs::write(at.join("server-runtime.json"), format!(r#"{{"pid":{pid}}}"#)).unwrap()
    };
    assert_eq!(started(&home, &me), Ok(None)); // no record
    put(std::process::id());
    let now = now() * 1000;
    assert!(started(&home, &me).unwrap().is_some_and(|t| t <= now + 1000 && t > now - 3_600_000));
    assert_eq!(started(&home, "t3 code"), Ok(None)); // the ID was reused by another program
    put(4_000_000_000); // no such process
    assert_eq!(started(&home, &me), Ok(None));
    fs::remove_dir_all(home).unwrap();
}

pub(super) fn space(b: &mut Batch) -> Read<()> {
    let mut n = 0;
    // SAFETY: Constant local root and a writable u64.
    unsafe { GetDiskFreeSpaceExW(w!("C:\\"), Some(&mut n), None, None) }
        .map_err(|_| "free space unavailable")?;
    b.fact("pc", "free_bytes", n);
    Ok(())
}

pub fn usage() -> io::Result<(u64, u64, f64)> {
    let mut mem = PROCESS_MEMORY_COUNTERS::default();
    let mut io = IO_COUNTERS::default();
    // SAFETY: Both structures have the required length. The current process pseudo-handle stays valid.
    unsafe {
        let this = GetCurrentProcess();
        GetProcessMemoryInfo(this, &mut mem, size_of::<PROCESS_MEMORY_COUNTERS>() as u32)
            .map_err(io::Error::other)?;
        GetProcessIoCounters(this, &mut io).map_err(io::Error::other)?;
        Ok((
            mem.PeakWorkingSetSize as u64,
            io.ReadTransferCount,
            times(this).map_err(io::Error::other)?.1 as f64 / 1e7,
        ))
    }
}

fn output(cmd: &mut Command, timeout: Duration) -> Read<(bool, Vec<u8>)> {
    let mut child = cmd
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(error)?;
    let until = Instant::now() + timeout;
    let pipe = child.stdout.take().unwrap();
    let read = std::thread::Builder::new().name("provider stdout".into()).spawn(move || -> Read<Vec<u8>> {
        let mut bytes = Vec::new();
        pipe.take(2_000_001)
            .read_to_end(&mut bytes)
            .map_err(error)?;
        if bytes.len() > 2_000_000 {
            return Err("provider reply too large".into());
        }
        Ok(bytes)
    }).expect("a thread");
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return Ok((
                    status.success(),
                    read.join().map_err(|_| "provider pipe failed")??,
                ));
            }
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("provider timed out".into());
            }
        }
    }
}

/// The queue keeps its list in a file beside it, so nothing has to be started to read it. This is what's in it besides the
/// list itself.
#[derive(serde::Deserialize)]
struct Written {
    snapshot: Snapshot,
}
#[derive(serde::Deserialize)]
struct Snapshot {
    version: u32,
    written_at: f64,
}
/// The last list the queue itself was asked for, and when, and the last one the file held.
#[derive(Default)]
pub(super) struct Asked {
    file: Option<Vec<u8>>,
    at: Option<std::time::Instant>,
    said: Option<Vec<u8>>,
}
/// Older than this, or from further ahead than a clock can be off, the file isn't kept up any more.
const FRESH: std::ops::RangeInclusive<f64> = -5. ..=30.;
/// Asking the queue costs most of a second of processor time, so it's done this often at most.
const ASK: Duration = Duration::from_secs(60);

pub(super) fn jobs(script: &Path) -> Read<Vec<u8>> {
    static ASKED: std::sync::Mutex<Asked> = std::sync::Mutex::new(Asked { file: None, at: None, said: None });
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64();
    jobs_from(script, now, &mut ASKED.lock().unwrap_or_else(|e| e.into_inner()), |_| Err("Queue snapshot unavailable".into()))
}
pub(super) fn jobs_from(script: &Path, now: f64, asked: &mut Asked, ask: impl FnOnce(&Path) -> Read<Vec<u8>>) -> Read<Vec<u8>> {
    let good = |b: &Vec<u8>| serde_json::from_slice::<Written>(b).is_ok_and(|w| w.snapshot.version == 1 && FRESH.contains(&(now - w.snapshot.written_at)));
    if let Some(list) = whole_file(&script.with_file_name("jobs.json")).or_else(|| asked.file.take()).filter(good) {
        asked.file = Some(list.clone());
        // What was asked for before is older than this.
        asked.said = None;
        return Ok(list);
    }
    if asked.at.is_none_or(|t| t.elapsed() >= ASK) {
        asked.at = Some(std::time::Instant::now());
        asked.said = Some(ask(script)?);
    }
    asked.said.clone().ok_or_else(|| "queue provider unavailable".into())
}
/// Windows refuses a read at the moment the file is swapped for a newer one. None if it goes on refusing.
fn whole_file(p: &Path) -> Option<Vec<u8>> {
    for again in 0..6 {
        match std::fs::read(p) {
            Ok(b) => return Some(b),
            // An answer that can't be fresh, so the last one isn't kept for a file that's gone.
            Err(e) if e.kind() == io::ErrorKind::NotFound && again > 0 => return Some(vec![]),
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    None
}
/// How long the map waits for Git. The tests make real repositories, and on a busy PC Git can take longer than this to answer. What
/// happens then has a test of its own.
const GIT: Duration = Duration::from_secs(if cfg!(test) { 60 } else { 4 });

pub(super) fn git(b: &mut Batch, id: &str, p: &Path) -> Read<()> {
    if !p.join(".git").exists() {
        for k in ["head", "origin_main"] {
            b.unknown(id, k, "No git repository here");
        }
        return Ok(());
    }
    // A bracketed last letter makes --glob an exact match without git
    // appending /*. Restrict decorations to the two refs, even when equal.
    let mut command = Command::new("git");
    command
        .current_dir(p)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .args([
            "--no-pager",
            "-c",
            "core.fsmonitor=false",
            "log",
            "--no-walk=unsorted",
            "--no-show-signature",
            "--decorate=full",
            "--decorate-refs=refs/remotes/origin/main",
            "--decorate-refs=HEAD",
            "--format=%H %ct %D",
            "HEAD",
            "--glob=refs/remotes/origin/mai[n]",
            "--",
        ]);
    let (ok, data) = output(&mut command, GIT)?;
    let text = std::str::from_utf8(&data).map_err(|_| INVALID)?;
    for (k, reference) in [
        ("head", "HEAD"),
        ("origin_main", "refs/remotes/origin/main"),
    ] {
        let row = text
            .lines()
            .map(|s| s.splitn(3, ' ').collect::<Vec<_>>())
            .find(|fields| {
                fields.len() == 3
                    && fields[2].split(", ").any(|r| {
                        r == reference
                            || r.split_once(" -> ")
                                .is_some_and(|(name, _)| name == reference)
                    })
            });
        if !ok || row.is_none() {
            b.unknown(id, k, "Local ref absent or unreadable");
            continue;
        }
        let row = row.unwrap();
        let sha = row[0];
        let date: i64 = row[1].parse().map_err(|_| INVALID)?;
        if ![40, 64].contains(&sha.len()) || !sha.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(INVALID.into());
        }
        b.fact(id, k, json!({"commit":sha,"at":date}));
    }
    Ok(())
}

// Compare file identity before reusing row numbers, including when a replacement
// database has the same length and timestamp. Identity never goes into map.json.
/// The short name Windows gave a folder, such as SAMPLE~1. None if it has none, or isn't there.
pub(super) fn short_name(path: &Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut out = [0u16; 1024];
    // SAFETY: the path ends with a zero, and the buffer's length goes with it.
    let n = unsafe { windows::Win32::Storage::FileSystem::GetShortPathNameW(windows::core::PCWSTR(path.as_ptr()), Some(&mut out)) } as usize;
    let short = String::from_utf16(out.get(..n).filter(|s| !s.is_empty())?).ok()?;
    Some(short.rsplit(['\\', '/']).next()?.to_lowercase()).filter(|s| s.contains('~'))
}
pub(super) fn identity(path: &Path) -> Read<u64> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Storage::FileSystem::{
        FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
    };
    let file = File::open(path).map_err(error)?;
    let mut id = FILE_ID_INFO::default();
    // SAFETY: The open file owns the handle. The output is a writable FILE_ID_INFO.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileIdInfo,
            (&raw mut id).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    }
    .map_err(|_| "database identity unavailable")?;
    let mut hash = DefaultHasher::new();
    id.VolumeSerialNumber.hash(&mut hash);
    id.FileId.Identifier.hash(&mut hash);
    Ok(hash.finish())
}
