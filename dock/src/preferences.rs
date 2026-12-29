//! One transaction for both the tray and the dock.
use std::io::{self, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

fn lock(folder: &Path) -> io::Result<std::fs::File> {
    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x04000000;
    let start = Instant::now();
    let name = folder.join("dock.json.lock");
    loop {
        match std::fs::OpenOptions::new().write(true).create(true).truncate(false)
            .share_mode(0).custom_flags(FILE_FLAG_DELETE_ON_CLOSE).open(&name) {
            Err(e) if matches!(e.raw_os_error(), Some(32 | 5)) && start.elapsed() < Duration::from_millis(950) => {
                std::thread::sleep(Duration::from_millis(10));
            }
            result => return result,
        }
    }
}

/// A stand-in for a slow disk: a test holds the flush for as long as this file is there.
#[cfg(not(feature = "released"))]
fn hold(folder: &Path) {
    while folder.join("dock-fixture.txt").is_file() && folder.join("hold-save.txt").is_file() {
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub type Settings = serde_json::Map<String, serde_json::Value>;
#[allow(dead_code)]
pub fn change<T>(folder: &Path, update: impl FnOnce(&mut Settings) -> T) -> io::Result<T> {
    save(folder, update, || ())
}

/// The answer, and what to write if anything changed.
fn updated<T>(folder: &Path, update: impl FnOnce(&mut Settings) -> T) -> io::Result<(T, Option<Vec<u8>>)> {
    let mut value: Settings = match std::fs::read(folder.join("dock.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Default::default(),
        Err(error) => return Err(error),
    };
    let original = value.clone();
    let answer = update(&mut value);
    let bytes = if value == original { None } else { Some(serde_json::to_vec_pretty(&value)?) };
    Ok((answer, bytes))
}

/// The same for a thread that nobody waits on. It tells the answer as soon as the file is read, and then gives the disk as
/// long as it needs. A slow save isn't a failed one, and only this thread can publish it, so it can't land late.
#[allow(dead_code)]
pub fn change_in_turn<T>(folder: &Path, update: impl FnOnce(&mut Settings) -> T, answered: impl FnOnce(&T)) -> io::Result<T> {
    std::fs::create_dir_all(folder)?;
    let _guard = lock(folder)?;
    let (answer, bytes) = updated(folder, update)?;
    answered(&answer);
    let Some(bytes) = bytes else { return Ok(answer) };
    let next = folder.join(format!("dock-session.{}.tmp", std::process::id()));
    // Only the holder of the lock writes this name, so one that's already there was left by a program that ended.
    let mut file = std::fs::OpenOptions::new().create(true).truncate(true).write(true).open(&next)?;
    #[cfg(not(feature = "released"))]
    hold(folder);
    let wrote = file.write_all(&bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = wrote.and_then(|_| std::fs::rename(&next, folder.join("dock.json")));
    if result.is_err() { let _ = std::fs::remove_file(next); }
    result.map(|_| answer)
}

fn save<T>(folder: &Path, update: impl FnOnce(&mut Settings) -> T, flushed: impl FnOnce() + Send + 'static) -> io::Result<T> {
    std::fs::create_dir_all(folder)?;
    // Both programs acquire this before reading, through the rename.
    // Windows closes it even after a crash. Never lock the file being replaced.
    let _guard = lock(folder)?;
    let path = folder.join("dock.json");
    let (answer, bytes) = updated(folder, update)?;
    let Some(bytes) = bytes else { return Ok(answer) };
    let next = folder.join(format!("dock-session.{}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new().create_new(true).write(true).open(&next)?;
    // Only this caller can publish the result. A late flush after a
    // timeout can never replace a newer setting.
    let (sent, done) = std::sync::mpsc::channel();
    #[cfg(not(feature = "released"))]
    let held = folder.to_owned();
    let started = std::thread::Builder::new().name("save dock".into()).spawn(move || {
        #[cfg(not(feature = "released"))]
        hold(&held);
        let wrote = file.write_all(&bytes).and_then(|_| file.sync_all());
        drop(file);
        flushed();
        let _ = sent.send(wrote);
    });
    let result = started.and_then(|_| done.recv_timeout(Duration::from_millis(900))
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?)
        .and_then(|_| std::fs::rename(&next, path));
    if result.is_err() { let _ = std::fs::remove_file(next); }
    result.map(|_| answer)
}

#[test]
fn late_completion_cannot_put_an_old_choice_back() {
    use std::sync::mpsc::channel;
    let folder = std::env::temp_dir().join(format!("rocker-save-{}-{:?}", std::process::id(), std::thread::current().id()));
    std::fs::create_dir(&folder).unwrap();
    let (resume, wait) = channel();
    let (end, finished) = channel();
    let old = save(&folder, |s| s.insert("always".into(), true.into()), move || {
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        end.send(()).unwrap();
    });
    assert_eq!(old.unwrap_err().kind(), io::ErrorKind::TimedOut);
    change(&folder, |s| s.insert("always".into(), false.into())).unwrap();
    resume.send(()).unwrap();
    finished.recv_timeout(Duration::from_secs(5)).unwrap();
    let file = folder.join("dock.json");
    let saved: Settings = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved["always"], false);
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(folder).unwrap();
}
