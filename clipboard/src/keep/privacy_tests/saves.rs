//! The tray and the installer have their own cached settings. Run this same test in a second process, using pipes
//! to stop a save between its read and its write. Neither process ever starts a clipboard listener.
use super::*;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::Duration;

const PARENT: &str = "ROCKER_TEST_SAVES_PARENT";
const WAIT: Duration = Duration::from_secs(10);

fn folder(pid: u32) -> PathBuf {
    std::env::temp_dir().join(format!("rocker-clip-two-writers-{pid}"))
}

/// Says why a save failed. It holds no copies, only what the settings file did.
struct Aloud;
impl Host for Aloud {
    fn log(&self, line: &str) { eprintln!("{line}"); }
}

fn writer(folder: &Path) -> Arc<Keeper> {
    let keeper = Keeper::start(folder, win::now, Arc::new(Aloud));
    keeper.finish();
    // Release the history store before the other program starts. Only the preferences are under test.
    keeper.stop();
    keeper
}

fn other_writer(pid: u32) {
    let keeper = writer(&folder(pid));
    println!("ready");
    for request in io::stdin().lock().lines() {
        let case = request.unwrap();
        println!("started");
        keeper.change(|s| {
            println!("editing");
            match case.as_str() {
                "same" | "different" => s.keep = 30,
                "late" => s.keep = 7,
                "off" => s.on = false,
                "on" => s.on = true,
                _ => panic!("unknown case"),
            }
        });
        assert!(!lock(&keeper.policy).unsaved);
        println!("saved");
    }
}

#[test]
fn saves_from_two_processes() {
    if let Ok(pid) = std::env::var(PARENT) { return other_writer(pid.parse().unwrap()); }
    let pid = std::process::id();
    let home = folder(pid);
    fs::create_dir(&home).unwrap();
    let file = home.join("settings.txt");
    fs::write(&file, "on=1\nkeep=7\n").unwrap();
    let keeper = writer(&home);
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "keep::privacy_tests::saves::saves_from_two_processes", "--nocapture"])
        .env(PARENT, pid.to_string()).creation_flags(0x08000000)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut request = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let (tx, rx) = channel();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if tx.send(line).is_err() { break; }
        }
    });
    let hear = |word: &str| {
        let until = std::time::Instant::now() + WAIT;
        while !rx.recv_timeout(until.saturating_duration_since(std::time::Instant::now())).unwrap().ends_with(word) {}
    };
    hear("ready");
    let mut failed = Vec::new();
    for case in ["same", "late", "different"] {
        let mut overlap = false;
        keeper.change(|s| {
            match case {
                "same" => s.keep = 30,
                "late" => s.keep = 1,
                _ => s.ignore = vec!["notes.exe".into()],
            }
            writeln!(request, "{case}").unwrap();
            hear("started");
            overlap = rx.recv_timeout(Duration::from_millis(150)).is_ok();
        });
        hear("saved");
        let saved = Settings::load(&file);
        if overlap || saved.keep != (if case == "late" { 7 } else { 30 })
            || case == "different" && saved.ignore != ["notes.exe"] {
            failed.push(case);
        }
    }
    // A stale counter update must neither restore consent nor cancel a new opt-in.
    for (case, on) in [("off", false), ("on", true)] {
        keeper.change(|s| s.on = !on);
        writeln!(request, "{case}").unwrap();
        hear("saved");
        keeper.change(|s| s.skipped.1 += 1);
        let saved = Settings::load(&file);
        if saved.on != on || keeper.is_on() != on || saved.ignore != ["notes.exe"] || saved.keep != 30 {
            failed.push(case);
        }
    }
    drop(request);
    let success = child.wait().unwrap().success();
    reader.join().unwrap();
    fs::remove_dir_all(home).unwrap();
    assert!(success);
    assert!(failed.is_empty(), "overlapping edit or lost preference: {failed:?}");
}

#[test]
fn unreadable_settings_keep_the_old_choices_and_an_off_veto() {
    use std::os::windows::fs::OpenOptionsExt;
    let home = std::env::temp_dir().join(format!("rocker-unreadable-{}", std::process::id()));
    fs::create_dir(&home).unwrap();
    let file = home.join("settings.txt");
    let old = "on=1\nkeep=1\nignore=notes.exe\n";
    fs::write(&file, old).unwrap();
    let keeper = writer(&home);
    let held = fs::File::options().read(true).share_mode(0).open(&file).unwrap();
    keeper.change(|s| s.on = false);
    drop(held);
    assert!(!keeper.is_on() && !Settings::enabled_in(&home));
    assert_eq!(fs::read_to_string(&file).unwrap(), old);
    keeper.change(|s| s.skipped.1 += 1);
    let saved = Settings::load(&file);
    fs::remove_dir_all(home).unwrap();
    assert!(!saved.on && saved.keep == 1 && saved.ignore == ["notes.exe"]);
}

#[test]
fn saves_report_a_busy_file_and_keep_a_failed_off() {
    use std::os::windows::fs::OpenOptionsExt;
    #[derive(Default)]
    struct Log(Mutex<Vec<String>>);
    impl Host for Log {
        fn log(&self, line: &str) { lock(&self.0).push(line.into()); }
    }
    let home = std::env::temp_dir().join(format!("rocker-busy-{}", std::process::id()));
    fs::create_dir(&home).unwrap();
    let file = home.join("settings.txt");
    fs::write(&file, "on=1\nkeep=7\n").unwrap();
    let log = Arc::new(Log::default());
    let keeper = Keeper::start(&home, win::now, log.clone());
    keeper.finish();
    keeper.stop();
    let guard = fs::File::options().create_new(true).write(true).share_mode(0).open(file.with_extension("lock")).unwrap();
    let (release, wait) = channel();
    let holder = std::thread::spawn(move || {
        let _ = wait.recv_timeout(Duration::from_secs(4));
        drop(guard);
    });
    keeper.change(|s| s.on = false);
    let failed = release.send(()).is_ok() && lock(&keeper.policy).unsaved && !keeper.is_on()
        && Settings::load(&file).on && lock(&log.0).iter().any(|line| line.contains("FAILED to save"));
    holder.join().unwrap();
    keeper.change(|s| s.keep = 30);
    let saved = Settings::load(&file);
    fs::remove_dir_all(home).unwrap();
    assert!(failed, "no timely warning about the blocked save");
    assert!(!saved.on && saved.keep == 30 && !keeper.is_on());
}

#[test]
fn a_damaged_file_is_replaced_by_the_choices_in_use() {
    let home = std::env::temp_dir().join(format!("rocker-damaged-{}", std::process::id()));
    fs::create_dir(&home).unwrap();
    let file = home.join("settings.txt");
    fs::write(&file, "on=1\nkeep=1\nignore=notes.exe\n").unwrap();
    let keeper = writer(&home);
    let harm = || fs::write(&file, b"on=1\nkeep=7\n\xff\xfe\x00").unwrap();
    harm();
    let first = keeper.change(|s| s.skipped.1 += 1);
    let kept = Settings::load(&file);
    // A switch-off that only got as far as its veto still holds.
    harm();
    fs::write(file.with_extension("off"), "on=0\n").unwrap();
    let second = keeper.change(|s| s.keep = 30);
    let off = Settings::load(&file);
    // One found damaged at the start says off, and his next choice is saved.
    harm();
    let fresh = writer(&home);
    let started_off = !fresh.is_on();
    let third = fresh.change(|s| s.on = true);
    let on = Settings::load(&file);
    fs::remove_dir_all(home).unwrap();
    assert!(first && kept.on && kept.keep == 1 && kept.ignore == ["notes.exe"], "{kept:?}");
    assert!(second && !off.on && off.keep == 30 && off.ignore == ["notes.exe"], "{off:?}");
    assert!(started_off && third && on.on, "{on:?}");
}
