//! The starter that stands in for Windows' Task Manager, made to fail on purpose. Nothing here touches the real one: what it
//! falls back to is a copy of this file under a name of its own, on a desktop nobody can see.
//!
//! The starter here is another copy of this file, which runs `takeover::starter`, the one thing the starter program does.
//! The test used to need the built starter at the place the build had put it, so it failed wherever the test programs are
//! run without the rest of the build (the weekly upkeep is one). Where the built starter is there, it's tested as well.
//!
//! The last test writes to the registry for that copy, so it needs an administrator. tests/try_takeover.ps1 runs it.

use std::cell::Cell;
use std::fs;
use std::mem::{size_of, zeroed};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::thread::sleep;
use std::time::{Duration, Instant};

use desk_control::pc::read::wide;
use desk_control::takeover::{NO_LONGER, State, Takeover, command_line, start_past, starter};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::StationsAndDesktops::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Where the build puts the starter. It isn't always there, and it can be older than this test.
const BUILT: &str = env!("CARGO_BIN_EXE_rocker-starter");
/// A copy of this file that does what the starter does.
const STARTER: &str = "desk-control-starter-copy.exe";
const STAND_IN: &str = "desk-control-stand-in.exe";
/// A second copy, which stands for any program that isn't Windows' own.
const OTHER: &str = "desk-control-another.exe";
const ANOTHER: &str = "another program: ";
const RAN: &str = "DESK_TEST_RAN";

/// Two checkouts that run this at the same moment would share its desktop and its tray's name. DESK_TEST_NAME gives a run
/// names of its own, as it does for the Python tests. Without it every name here is what it always was.
fn run_name() -> String {
    std::env::var("DESK_TEST_NAME").map(|n| format!("-{n}")).unwrap_or_default()
}

/// One of the names the starter looks for, or one of this test's own windows.
fn named(what: &str) -> String {
    format!("desk-control-test{}-{what}", run_name())
}

/// The stages share the names the starter looks for, so one test has the stage at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Which copy this is, if it's one that writes down how it was started. The tests themselves do nothing in any copy.
fn copy() -> Option<&'static str> {
    let me = std::env::current_exe().ok()?;
    if me.ends_with(STAND_IN) || me.ends_with(STARTER) { Some("") } else { me.ends_with(OTHER).then_some(ANOTHER) }
}

/// Not a test. A copy runs this, and writes down how it was started. The starter's copy does the starter's work.
#[test]
fn stand_in() {
    if std::env::current_exe().is_ok_and(|me| me.ends_with(STARTER)) {
        std::process::exit(starter(&command_line()));
    }
    let (Some(which), Some(file)) = (copy(), std::env::var_os(RAN)) else { return };
    let before = fs::read_to_string(&file).unwrap_or_default();
    let line: Vec<_> = std::env::args().skip(1).collect();
    fs::write(file, format!("{before}{which}{}\n", line.join(" "))).unwrap();
}

thread_local! {
    /// What our pretend tray does when it's asked for This PC.
    static SHOWS: Cell<bool> = const { Cell::new(false) };
    static ASKED: Cell<u32> = const { Cell::new(0) };
    /// How often it heard that he has Windows' own now.
    static NEVER_MIND: Cell<u32> = const { Cell::new(0) };
}

unsafe extern "system" fn on_message(w: HWND, m: u32, a: WPARAM, b: LPARAM) -> LRESULT {
    unsafe {
        if m == RegisterWindowMessageW(wide(&named("starter-tab")).as_ptr()) {
            if a == NO_LONGER as usize {
                NEVER_MIND.set(NEVER_MIND.get() + 1);
                return 0;
            }
            ASKED.set(ASKED.get() + 1);
            if SHOWS.get() {
                window(&named("shown"), true);
            }
            return 0;
        }
        DefWindowProcW(w, m, a, b)
    }
}

fn window(class: &str, ours: bool) -> HWND {
    unsafe {
        let here = GetModuleHandleW(null());
        let class = wide(class);
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(on_message), hInstance: here, lpszClassName: class.as_ptr(), ..zeroed() });
        let style = WS_OVERLAPPEDWINDOW | if ours { WS_VISIBLE } else { 0 };
        let w = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), style, 0, 0, 200, 100, null_mut(), null_mut(), here, null());
        assert!(!w.is_null());
        if ours {
            SetPropW(w, wide(&named("starter-window")).as_ptr(), 1 as HANDLE);
        }
        w
    }
}

struct Stage {
    folder: PathBuf,
    starter: PathBuf,
    desk: HDESK,
    before: HDESK,
    name: Vec<u16>,
}

impl Stage {
    fn new(name: &str) -> Stage {
        let folder = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        // Never inherit files from an earlier process that had the same PID.
        fs::create_dir(&folder).expect("the starter needs a fresh test directory");
        // The copy has no console, or Windows might open one on the real desktop.
        let mut program = fs::read(std::env::current_exe().unwrap()).unwrap();
        let header = u32::from_le_bytes(program[0x3C..0x40].try_into().unwrap()) as usize;
        program[header + 0x5C] = 2;
        for copy in [STAND_IN, OTHER, STARTER] {
            fs::write(folder.join(copy), &program).unwrap();
        }
        let starter = folder.join(STARTER);
        // The starter takes these from us. With the first, it only looks for the pretend tray and window.
        unsafe {
            // With a name of its own, so it never meets another test's tray.
            std::env::set_var("DESK_CONTROL_TEST", format!("{}-starter", run_name()));
            std::env::set_var("DESK_CONTROL_FAKE", &folder);
            // What the starter opens in place of Windows' own Task Manager, which no test ever starts.
            std::env::set_var("DESK_CONTROL_STAND_IN", folder.join(STAND_IN));
            std::env::set_var(RAN, folder.join("ran.txt"));
            let name = wide(&format!("{name}{}", run_name()));
            let before = GetThreadDesktop(GetCurrentThreadId());
            let desk = CreateDesktopW(name.as_ptr(), null(), null(), 0, GENERIC_ALL, null());
            assert!(!desk.is_null() && SetThreadDesktop(desk) != 0);
            Stage { folder, starter, desk, before, name }
        }
    }

    fn line(&self) -> String {
        format!("\"{}\" stand_in --exact /4", self.folder.join(STAND_IN).display())
    }

    /// Start a program and answer our windows' messages until it's finished.
    fn run(&self, line: &str) -> Duration {
        let since = Instant::now();
        unsafe {
            let mut desk = self.name.clone();
            let start = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, lpDesktop: desk.as_mut_ptr(), ..zeroed() };
            let mut p: PROCESS_INFORMATION = zeroed();
            assert_ne!(CreateProcessW(null(), wide(line).as_mut_ptr(), null(), null(), 0, 0, null(), null(), &start, &mut p), 0, "{line}");
            let mut m = zeroed();
            while MsgWaitForMultipleObjects(1, &p.hProcess, 0, 10_000, QS_ALLINPUT) == WAIT_OBJECT_0 + 1 {
                while PeekMessageW(&mut m, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&m);
                }
            }
            assert_eq!(WaitForSingleObject(p.hProcess, 0), WAIT_OBJECT_0, "it's still going");
            CloseHandle(p.hThread);
            CloseHandle(p.hProcess);
        }
        since.elapsed()
    }

    /// How the copy was started since the last time this was asked, one line for each.
    fn ran(&self) -> Vec<String> {
        let file = self.folder.join("ran.txt");
        let end = Instant::now() + Duration::from_secs(3);
        while !file.exists() && Instant::now() < end {
            sleep(Duration::from_millis(20));
        }
        sleep(Duration::from_millis(400)); // long enough for a second one to show up
        let text = fs::read_to_string(&file).unwrap_or_default();
        let _ = fs::remove_file(file);
        text.lines().map(str::to_string).collect()
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        unsafe {
            SetThreadDesktop(self.before);
            CloseDesktop(self.desk);
        }
        let _ = fs::remove_dir_all(&self.folder);
    }
}

const ONCE: [&str; 1] = ["stand_in --exact /4"];

/// Every way ours can fail, then the one where it doesn't. `line` is what gets started each time.
fn every_way(stage: &Stage, line: &str) {
    // The tray isn't running, and nothing beside the starter says where the app is.
    assert!(!stage.folder.join(desk_control::place::PROGRAM).try_exists().unwrap());
    let took = stage.run(line);
    assert_eq!(stage.ran(), ONCE);
    println!("no tray:          Windows' own after {} ms", took.as_millis());

    // The tray hears, and no window comes.
    let tray = window(&named("starter-tray"), false);
    let took = stage.run(line);
    assert_eq!(ASKED.replace(0), 1);
    assert_eq!(NEVER_MIND.replace(0), 1, "the tray wasn't told he has Windows' own");
    // Two seconds, and then however long a busy PC takes to start two programs. On a quiet one that's under half a second.
    assert!(took >= Duration::from_secs(2) && took < Duration::from_secs(5), "{took:?}");
    assert_eq!(stage.ran(), ONCE);
    println!("no window:        Windows' own after {} ms", took.as_millis());

    // A window is there, but it's stuck.
    let desk = stage.desk as usize;
    let (stuck, is) = std::sync::mpsc::channel();
    let (done, wait) = std::sync::mpsc::channel::<()>();
    let other = std::thread::spawn(move || unsafe {
        SetThreadDesktop(desk as HDESK);
        let w = window(&named("stuck"), true);
        stuck.send(()).unwrap();
        let _ = wait.recv();
        DestroyWindow(w);
    });
    is.recv().unwrap();
    let took = stage.run(line);
    done.send(()).unwrap();
    other.join().unwrap();
    assert_eq!(ASKED.replace(0), 1);
    assert_eq!(NEVER_MIND.replace(0), 1, "the tray wasn't told he has Windows' own");
    assert_eq!(stage.ran(), ONCE);
    println!("a stuck window:   Windows' own after {} ms", took.as_millis());

    // And when it works, Windows' own stays shut.
    SHOWS.set(true);
    let took = stage.run(line);
    SHOWS.set(false);
    assert_eq!(ASKED.replace(0), 1);
    assert_eq!(NEVER_MIND.replace(0), 0, "the tray was told to forget a window that came");
    assert!(stage.ran().is_empty());
    println!("ours works:       ours after {} ms, and Windows' own stayed shut", took.as_millis());
    unsafe {
        DestroyWindow(FindWindowW(wide(&named("shown")).as_ptr(), null()));
        DestroyWindow(tray);
    }
}

#[test]
fn windows_own_opens_whenever_ours_does_not() {
    if copy().is_some() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let stage = Stage::new("desk-control-starter-test");
    // Just as Windows would start it: the starter, then what was asked for.
    every_way(&stage, &format!("\"{}\" {}", stage.starter.display(), stage.line()));
}

/// Windows hands the starter the program it was going to start. The starter used to run that line as it came, so
/// whoever could start the starter chose what it ran. Now it's only ever Windows' own, with the words that came after.
fn never_what_it_is_handed(stage: &Stage, starter: &Path) {
    let another = stage.folder.join(OTHER);
    stage.run(&format!("\"{}\" \"{}\" stand_in --exact /4", starter.display(), another.display()));
    assert_eq!(stage.ran(), ONCE, "Windows' own with the words that came after, and never the program on the line");
    // And with fewer words after it.
    stage.run(&format!("\"{}\" \"{}\" stand_in --exact", starter.display(), another.display()));
    assert_eq!(stage.ran(), ["stand_in --exact"]);
}

#[test]
fn the_starter_never_runs_the_program_it_is_handed() {
    if copy().is_some() {
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let stage = Stage::new("desk-control-handed-test");
    never_what_it_is_handed(&stage, &stage.starter);
}

/// The same two for the starter program itself, wherever the build left one. It's looked for when the test runs and
/// never carried inside it: a test is built before the starter is, so it would carry the starter from the build before.
#[test]
fn the_built_starter_does_the_same() {
    if copy().is_some() {
        return;
    }
    let built = Path::new(BUILT);
    if !built.is_file() {
        println!("NOT TESTED: the built starter isn't here, so only the copy was tested.");
        return;
    }
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let stage = Stage::new("desk-control-built-test");
    // At its build location the starter can find and launch the real sibling window.
    // Copy only the starter and refuse any binary without the stand-in fallback.
    let isolated = stage.folder.join("rocker-starter.exe");
    fs::copy(built, &isolated).unwrap();
    let image = fs::read(&isolated).unwrap();
    for marker in ["DESK_CONTROL_FAKE", "DESK_CONTROL_STAND_IN"] {
        assert!(image.windows(marker.len()).any(|w| w == marker.as_bytes()), "expected a test starter with {marker}");
    }
    never_what_it_is_handed(&stage, &isolated);
    every_way(&stage, &format!("\"{}\" {}", isolated.display(), stage.line()));
}

/// Whatever goes wrong below, the copy's entry is taken out again.
struct Undo<'a>(&'a Takeover);

impl Drop for Undo<'_> {
    fn drop(&mut self) {
        let _ = self.0.turn_off();
    }
}

#[test]
#[ignore = "needs an administrator: tests/try_takeover.ps1"]
fn windows_starts_ours_and_gives_its_own_back() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let folder = std::env::temp_dir().join(format!("desk-control-takeover-{}", std::process::id()));
    let t = Takeover { program: STAND_IN.into(), folder: folder.clone() };
    // This has to come before the stage, which turns on the pretend settings for the starter and not for us.
    assert_eq!(t.state().unwrap(), State::Off);
    let stage = Stage::new("desk-control-takeover-test");
    let _undo = Undo(&t);

    stage.run(&stage.line());
    assert_eq!(stage.ran(), ONCE, "the copy runs on its own");

    // The starter is part of the install, so the switch copies nothing. Here the test puts it where an install would.
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::copy(BUILT, folder.join(desk_control::takeover::STARTER)).unwrap();
    std::fs::copy(BUILT, folder.join(desk_control::place::PROGRAM)).unwrap();
    assert!(t.ready(), "the switch is offered once both programs are in the folder");
    t.turn_on().unwrap();
    assert_eq!(t.state().unwrap(), State::On);
    println!("on: Windows now starts ours when the stand-in is asked for");
    every_way(&stage, &stage.line());
    start_past(&stage.line()).unwrap();
    assert_eq!(stage.ran(), ONCE, "the way past it works from anywhere");

    // Someone else's entry is never written over or taken out.
    let other = Takeover { program: STAND_IN.into(), folder: folder.join("other") };
    assert!(matches!(other.state().unwrap(), State::Other(_)));
    assert!(other.turn_on().is_err() && other.turn_off().is_err());
    assert_eq!(t.state().unwrap(), State::On);

    t.turn_off().unwrap();
    assert_eq!(t.state().unwrap(), State::Off);
    assert!(folder.join(desk_control::takeover::STARTER).is_file(), "the starter stays: it's part of the install, and only the entry goes");
    let _ = std::fs::remove_dir_all(&folder);
    stage.run(&stage.line());
    assert_eq!(stage.ran(), ONCE, "the copy runs on its own again");
    println!("off: the entry read back as gone, and the stand-in starts by itself again");
}
