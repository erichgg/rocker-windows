//! A plain text log next to the settings, so a failure can be traced later. Never sent anywhere.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, SyncSender, channel, sync_channel};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::SystemInformation::GetLocalTime;

const MAX_BYTES: u64 = 512 * 1024;

pub struct Log {
    path: PathBuf,
}

impl Log {
    pub fn new(home: &Path) -> Log {
        let path = home.join("desk.log");
        if fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES) {
            let _ = fs::rename(&path, home.join("desk.old.log"));
        }
        Log { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Now, as part of a file name that sorts by date.
    pub fn stamp() -> String {
        let mut t = unsafe { std::mem::zeroed() };
        unsafe { GetLocalTime(&mut t) };
        format!("{}-{:02}-{:02}-{:02}{:02}{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
    }

    /// A log that can't be written mustn't stop the lights from working, so errors are dropped here.
    pub fn line(&self, text: &str) {
        let mut t = unsafe { std::mem::zeroed() };
        unsafe { GetLocalTime(&mut t) };
        let line = format!(
            "{}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} [{}] {text}\n",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds, std::process::id()
        );
        write(self.path.clone(), line);
    }
}

fn append(path: &Path, line: &str) {
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// How long a line may hold up whoever wrote it. Normally it's on the disk well before this.
const HOLD_UP: Duration = Duration::from_millis(40);

/// On 29 December 2026 the tray stood still for 2 to 6 seconds, three times, while a line was being written. So lines have a thread of
/// their own. While the disk is slow nobody waits for it, and the lines still land in the order they were written.
struct Writer {
    send: Sender<(PathBuf, String, SyncSender<()>)>,
    waiting: Arc<AtomicUsize>,
}

impl Writer {
    fn start(append: fn(&Path, &str)) -> Option<Writer> {
        let (send, lines) = channel::<(PathBuf, String, SyncSender<()>)>();
        let waiting = Arc::new(AtomicUsize::new(0));
        let left = waiting.clone();
        std::thread::Builder::new().name("log".into()).stack_size(64 * 1024).spawn(move || {
            for (path, line, done) in lines {
                append(&path, &line);
                left.fetch_sub(1, Ordering::Relaxed);
                let _ = done.try_send(());
            }
        }).ok()?;
        Some(Writer { send, waiting })
    }

    fn write(&self, path: PathBuf, line: String) {
        let (done, written) = sync_channel(1);
        let first = self.waiting.fetch_add(1, Ordering::Relaxed) == 0;
        if self.send.send((path, line, done)).is_err() { return; }
        // So a program that's about to end has its last line on the disk. With lines waiting already, the disk is slow, and it goes on.
        if first { let _ = written.recv_timeout(HOLD_UP); }
    }

    fn flush(&self, most: Duration) {
        let end = Instant::now() + most;
        while self.waiting.load(Ordering::Relaxed) > 0 && Instant::now() < end { std::thread::sleep(Duration::from_millis(5)); }
    }
}

static WRITER: OnceLock<Option<Writer>> = OnceLock::new();

/// For a program that's about to end. It waits for the lines that aren't on the disk yet, and never for more than two seconds.
pub fn flush() {
    if let Some(Some(writer)) = WRITER.get() { writer.flush(Duration::from_secs(2)); }
}

fn write(path: PathBuf, line: String) {
    match WRITER.get_or_init(|| Writer::start(append)) {
        Some(writer) => writer.write(path, line),
        None => append(&path, &line),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slow(path: &Path, line: &str) {
        if line.starts_with("line 0\n") { std::thread::sleep(Duration::from_millis(600)); }
        append(path, line);
    }

    #[test]
    fn the_last_line_is_waited_for_and_never_for_long() {
        let path = std::env::temp_dir().join(format!("rocker-log-end-{}.txt", std::process::id()));
        let _ = fs::remove_file(&path);
        let writer = Writer::start(slow).unwrap();
        writer.write(path.clone(), "line 0\n".into());
        writer.write(path.clone(), "CRASH\n".into());
        let began = Instant::now();
        writer.flush(Duration::from_millis(50));
        assert!(began.elapsed() < Duration::from_millis(400));
        writer.flush(Duration::from_secs(10));
        assert_eq!(fs::read_to_string(&path).unwrap(), "line 0\nCRASH\n");
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn a_slow_disk_holds_nobody_up_and_every_line_lands_in_order() {
        let path = std::env::temp_dir().join(format!("rocker-log-{}.txt", std::process::id()));
        let _ = fs::remove_file(&path);
        let writer = Writer::start(slow).unwrap();
        writer.write(path.clone(), "before\n".into());
        let began = Instant::now();
        for n in 0..200 { writer.write(path.clone(), format!("line {n}\n")); }
        let took = began.elapsed();
        assert!(took < Duration::from_millis(400), "{took:?}");
        let all: String = std::iter::once("before\n".to_string()).chain((0..200).map(|n| format!("line {n}\n"))).collect();
        while fs::read_to_string(&path).unwrap_or_default() != all {
            assert!(began.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = fs::remove_file(&path);
    }
}
