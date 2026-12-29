//! Reading this PC, and closing and ending programs. Everything that's closed or ended here was started here.

use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

use desk_control::pc::apps::Kind;
use desk_control::pc::{Key, Reader, SHARED, Snapshot, act, read};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::StationsAndDesktops::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const ROLE: &str = "DESK_TEST_ROLE";
/// The program a starter starts.
const HELPER: &str = "DESK_TEST_HELPER";

/// Not a test. The others start this same file again, and it plays the small program they need.
#[test]
fn a_small_program_to_practise_on() {
    let Ok(role) = std::env::var(ROLE) else { return };
    match role.as_str() {
        "sleeper" => sleep(Duration::from_secs(60)),
        "starter" => {
            let helper = PathBuf::from(std::env::var_os(HELPER).unwrap());
            let mut child = practise(&helper, &helper, "sleeper");
            sleep(Duration::from_secs(60));
            let _ = child.kill();
            let _ = child.wait();
        }
        "window" | "asks" => window(role == "asks"),
        _ => {}
    }
}

/// "Do you want to save?" It's set before the window is there, because a test can find the window at once.
static ASKS: AtomicBool = AtomicBool::new(false);

fn window(asks: bool) {
    ASKS.store(asks, Ordering::Relaxed);
    unsafe extern "system" fn on_message(w: HWND, m: u32, a: WPARAM, b: LPARAM) -> LRESULT {
        unsafe {
            match m {
                WM_CLOSE if ASKS.load(Ordering::Relaxed) => 0,
                WM_DESTROY => {
                    PostQuitMessage(0);
                    0
                }
                _ => DefWindowProcW(w, m, a, b),
            }
        }
    }
    unsafe {
        let class = read::wide("desk-control-practice");
        let here = GetModuleHandleW(null());
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(on_message), hInstance: here, lpszClassName: class.as_ptr(), ..zeroed() });
        let w = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0, 0, 200, 100, null_mut(), null_mut(), here, null());
        SetTimer(w, 1, 60_000, None);
        let mut m = zeroed();
        // Only its own timer, because Windows' helper window on a hidden desktop has one too.
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 && !(m.message == WM_TIMER && m.hwnd == w) {
            DispatchMessageW(&m);
        }
    }
}

fn quiet(program: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let mut c = Command::new(program);
    c.creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    c
}

/// Two copies of this file. An app is known by where its file is, so the first is outside the T3 worktree and the temp folder.
/// In the temp folder it would count as a helper of whatever started it, and that's this test, which is named Rocker.
/// The second is in the temp folder on purpose: it's the helper the first one starts.
struct Practice { exe: PathBuf, helper: PathBuf, name: String }

impl Practice {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let test: String = std::env::var("DESK_TEST_NAME").unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        let name = format!("desk-control-pc-{test}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        // Use a different product name so the protected-process check agrees that this is a stand-in.
        let utf16 = |t: &str| t.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        let (ours, other) = (utf16("Rocker"), utf16("Others"));
        let mut bytes = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        while let Some(at) = bytes.windows(ours.len()).position(|w| w == ours) {
            bytes[at..at + ours.len()].copy_from_slice(&other);
        }
        let copy = |folder: PathBuf| {
            let folder = folder.join(&name);
            std::fs::create_dir(&folder).unwrap();
            let exe = folder.join("some-program.exe");
            std::fs::write(&exe, &bytes).unwrap();
            exe
        };
        let exe = copy(PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()));
        let helper = copy(PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("Temp"));
        Self { exe, helper, name }
    }

    fn start(&self, role: &str) -> Child { practise(&self.exe, &self.helper, role) }
}

impl Drop for Practice {
    fn drop(&mut self) {
        for exe in [&self.exe, &self.helper] {
            let _ = std::fs::remove_file(exe);
            if let Some(folder) = exe.parent() { let _ = std::fs::remove_dir(folder); }
        }
    }
}

fn practise(me: &std::path::Path, helper: &std::path::Path, role: &str) -> Child {
    quiet(me.to_str().unwrap()).args(["--exact", "a_small_program_to_practise_on"]).env(ROLE, role).env(HELPER, helper).spawn().unwrap()
}

fn offspring(parent: Key, practice: &Practice) -> Key {
    let name = practice.exe.file_name().unwrap().to_string_lossy();
    until(|| read::processes().unwrap().processes.iter().find(|p| p.parent == parent.id && p.name.eq_ignore_ascii_case(&name)).map(|p| p.key)).unwrap()
}

fn key(id: u32) -> Key {
    until(|| read::processes().unwrap().processes.iter().find(|p| p.key.id == id).map(|p| p.key)).expect("it's running")
}

/// The program and the console Windows gives it, which goes when it does.
fn itself(k: Key) -> Vec<Key> {
    let all = read::processes().unwrap().processes;
    all.iter().filter(|p| p.key == k || p.parent == k.id && p.name.eq_ignore_ascii_case("conhost.exe")).map(|p| p.key).collect()
}

fn until<T>(mut test: impl FnMut() -> Option<T>) -> Option<T> {
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if let Some(found) = test() {
            return Some(found);
        }
        sleep(Duration::from_millis(20));
    }
    None
}

fn adds_up(s: &Snapshot) {
    let t = &s.totals;
    assert_eq!(s.apps.iter().map(|a| a.using.memory).sum::<u64>(), t.memory_used);
    assert_eq!(s.apps.iter().map(|a| a.using.processes).sum::<u32>(), t.processes);
    let processor: f32 = s.apps.iter().map(|a| a.using.processor).sum();
    assert!((processor - t.processor).abs() < 0.1, "{processor} and {}", t.processor);
    for a in &s.apps {
        assert_eq!(a.parts.iter().map(|p| p.using.memory).sum::<u64>(), a.using.memory, "{}", a.name);
        for p in a.parts.iter().filter(|p| !p.processes.is_empty()) {
            assert_eq!(p.processes.iter().map(|p| p.using.memory).sum::<u64>(), p.using.memory, "{}", p.name);
        }
    }
}

#[test]
fn every_column_adds_up_to_the_pc() {
    let mut reader = Reader::new(true);
    let first = reader.read().unwrap();
    assert_eq!(first.totals.processor, 0.0, "nothing to compare with yet");
    for _ in 0..3 {
        sleep(Duration::from_millis(300));
        let s = reader.read().unwrap();
        adds_up(&s);
        assert!(s.totals.processor > 0.0 && s.totals.processor <= 100.0);
        assert!(s.totals.memory_used < s.totals.memory);
        let names: Vec<_> = s.apps.iter().map(|a| &a.name).collect();
        assert_eq!(names.len(), names.iter().collect::<HashSet<_>>().len(), "one row for each app");
        let shared = s.apps.iter().find(|a| a.name == SHARED).unwrap();
        assert!(shared.kind == Kind::Shared && shared.using.memory > 100 << 20);
        if let Some(card) = &s.totals.card {
            assert_eq!(s.apps.iter().map(|a| a.using.graphics).sum::<u64>(), card.used);
        }
    }
}

#[test]
fn ending_takes_only_the_one_that_was_meant() {
    let practice = Practice::new();
    let (mut one, mut other) = (practice.start("sleeper"), practice.start("sleeper"));
    let (k, stranger) = (key(one.id()), key(other.id()));
    // The same number with another start time is a different program.
    let done = act::end(&[Key { born: stranger.born - 1, ..stranger }]).unwrap();
    assert!(done.ended.is_empty() && other.try_wait().unwrap().is_none());
    let own = itself(k);
    let done = act::end(&[k]).unwrap();
    assert!(done.ended.contains(&k) && done.ended.iter().all(|e| own.contains(e)), "{:?} of {own:?}", done.ended);
    assert!(one.try_wait().unwrap().is_some() && other.try_wait().unwrap().is_none());
    assert!(act::still_running(&[k, stranger]).unwrap() == [stranger]);
    other.kill().unwrap();
    // One that's gone is fine.
    other.wait().unwrap();
    assert!(act::end(&[stranger]).unwrap().failed.is_empty());
}

#[test]
fn a_child_it_started_goes_with_it() {
    let practice = Practice::new();
    let mut starter = practice.start("starter");
    let k = key(starter.id());
    let child = offspring(k, &practice);
    let done = act::end(&[k]).unwrap();
    assert!(done.ended.contains(&k) && done.ended.contains(&child), "{:?}", done.ended);
    assert!(until(|| act::still_running(&[child]).unwrap().is_empty().then_some(())).is_some(), "the child was left behind");
    starter.wait().unwrap();
}

#[test]
fn stopping_a_job_takes_what_it_started_and_nothing_beside_it() {
    let practice = Practice::new();
    let (mut starter, mut beside) = (practice.start("starter"), practice.start("sleeper"));
    let (job, stays) = (key(starter.id()), key(beside.id()));
    let shell = offspring(job, &practice);
    // The same number with another start time isn't the job he was shown.
    assert!(act::stop_job(Key { born: job.born - 1, ..job }).unwrap().is_none());
    assert_eq!(act::still_running(&[job, shell, stays]).unwrap().len(), 3);
    let done = act::stop_job(job).unwrap().unwrap();
    assert!(done.ended.contains(&job) && done.ended.contains(&shell) && !done.ended.contains(&stays), "{:?}", done.ended);
    assert!(done.failed.is_empty() && done.admin.is_empty(), "{:?} {:?}", done.failed, done.admin);
    assert_eq!(act::still_running(&[job, shell, stays]).unwrap(), [stays]);
    assert!(act::stop_job(job).unwrap().is_none(), "it had finished by then");
    beside.kill().unwrap();
    beside.wait().unwrap();
    starter.wait().unwrap();
}

/// A desktop nobody can see, so the windows never reach his screen.
struct Hidden(HDESK, HDESK);

impl Hidden {
    fn new(practice: &Practice) -> Hidden {
        unsafe {
            let before = GetThreadDesktop(GetCurrentThreadId());
            let desk = CreateDesktopW(read::wide(&practice.name).as_ptr(), null(), null(), 0, GENERIC_ALL, null());
            assert!(!desk.is_null() && SetThreadDesktop(desk) != 0);
            Hidden(desk, before)
        }
    }

    fn start(&self, practice: &Practice, role: &str) -> Key {
        use std::os::windows::ffi::OsStrExt;
        let mut vars = std::env::vars_os().filter(|(k, _)| !k.to_string_lossy().eq_ignore_ascii_case(ROLE)).collect::<Vec<_>>();
        vars.push((ROLE.into(), role.into()));
        vars.sort_by_key(|(k, _)| k.to_string_lossy().to_ascii_uppercase());
        let mut env: Vec<u16> = vars.iter().flat_map(|(k, v)| k.encode_wide().chain([b'=' as u16]).chain(v.encode_wide()).chain([0])).collect();
        env.push(0);
        unsafe {
            let mut line = read::wide(&format!("\"{}\" --exact a_small_program_to_practise_on", practice.exe.display()));
            let mut desk = read::wide(&practice.name);
            let how = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, lpDesktop: desk.as_mut_ptr(), ..zeroed() };
            let mut p: PROCESS_INFORMATION = zeroed();
            let good = CreateProcessW(null(), line.as_mut_ptr(), null(), null(), 0, CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT, env.as_ptr().cast::<c_void>(), null(), &how, &mut p);
            assert_ne!(good, 0);
            CloseHandle(p.hThread);
            CloseHandle(p.hProcess);
            key(p.dwProcessId)
        }
    }
}

impl Drop for Hidden {
    fn drop(&mut self) {
        unsafe {
            SetThreadDesktop(self.1);
            CloseDesktop(self.0);
        }
    }
}

#[test]
fn closing_is_the_same_as_its_own_x() {
    let practice = Practice::new();
    let hidden = Hidden::new(&practice);
    // On a desktop of its own Windows adds one of its windows to the program's, so there can be two.
    let k = hidden.start(&practice, "window");
    assert!(until(|| act::close(&[k]).ok().flatten().filter(|n| *n > 0)).is_some());
    assert!(until(|| act::still_running(&[k]).unwrap().is_empty().then_some(())).is_some(), "it should have closed");

    // One that asks to save stays, and can be ended after.
    let k = hidden.start(&practice, "asks");
    assert!(until(|| act::close(&[k]).ok().flatten().filter(|n| *n > 0)).is_some());
    sleep(Duration::from_millis(500));
    assert_eq!(act::still_running(&[k]).unwrap(), [k]);
    let own = itself(k);
    let ended = act::end(&[k]).unwrap().ended;
    assert!(ended.contains(&k) && ended.iter().all(|e| own.contains(e)), "{ended:?} of {own:?}");

    // One with no window says so.
    let mut no_window = practice.start("sleeper");
    assert_eq!(act::close(&[key(no_window.id())]).unwrap(), Some(0));
    no_window.kill().unwrap();
    no_window.wait().unwrap();
}

#[test]
fn what_hasnt_started_says_which_day() {
    // Noon here, whatever the time zone is.
    let some = 1_798_459_200u64;
    let (hour, minute) = { let c = read::clock(some); (c[..2].parse::<u64>().unwrap(), c[3..].parse::<u64>().unwrap()) };
    let noon = some + 12 * 3600 - hour * 3600 - minute * 60;
    let says = |hours: f64, now: u64| read::coming(noon + (hours * 3600.0) as u64, now);
    const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
    let today = read::when((noon as i64 + 11_644_473_600) * 10_000_000); // which one it is here
    let first = DAYS.iter().position(|d| today.starts_with(d)).unwrap();
    let day = |n: usize| DAYS[(first + n) % 7];
    assert_eq!(says(2.0, noon), "Today, 14:00");
    assert_eq!(says(10.0, noon), "Today, 22:00");
    assert_eq!(says(12.5, noon), format!("{}, 00:30", day(1)));
    assert_eq!(says(35.5, noon), format!("{}, 23:30", day(1)));
    assert_eq!(says(12.5, noon + 23 * 1800), format!("{}, 00:30", day(1)), "half an hour before midnight");
    assert_eq!(says(12.5, noon + 12 * 3600), "Today, 00:30", "just after it");
    assert_eq!(says(36.5, noon), format!("{}, 00:30", day(2)));
    assert_eq!(says(7.0 * 24.0, noon), format!("{}, 12:00", day(0)), "a week from now still goes by its day");
    let later = says(8.0 * 24.0, noon);
    assert!(later.starts_with(&format!("{} ", &day(1)[..3])) && later.ends_with(" Jan, 12:00"), "{later}");
    assert_eq!(says(0.0, noon), "Due now");
}
