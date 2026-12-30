//! Route a second launch to the existing window. Timing runs use their own desktop and events.
use crate::{pc, save};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{CreateEventW, CreateMutexW, ReleaseMutex, ResetEvent, SetEvent, WaitForMultipleObjects, WaitForSingleObject, INFINITE};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::HSTRING;

// The install marker and the named Library event must agree.
const HAS_LIBRARY: bool = true;

// How long a window in sight gets to answer another launch.
const ANSWER: u32 = if cfg!(test) { 1000 } else { 10_000 };

// Slots 0..4 are shared with earlier builds (Map, Library, minimize, quit, reply).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page { Map = 0, Library = 1, Roadmap = 5, Calendar = 6 }

impl Page {
    fn from_arg(arg: &str) -> Self {
        match arg {
            "--library" | "time-library" | "time-rows" if HAS_LIBRARY => Self::Library,
            "--roadmap" => Self::Roadmap,
            "--calendar" => Self::Calendar,
            _ => Self::Map,
        }
    }
}

pub enum Request { Open(Page), Minimize, Quit }

// All pages share a single auto-reset reply. Only one launcher can
// have a request outstanding, even before the window starts listening.
struct Turn(HANDLE);
impl Drop for Turn {
    fn drop(&mut self) {
        // SAFETY: created and acquired by this thread, never shared with the listener.
        unsafe { let _ = ReleaseMutex(self.0); let _ = CloseHandle(self.0); }
    }
}

#[derive(Clone, Copy)]
pub struct Host {
    pub test: bool,
    pub practice: bool,
    pub page: Page,
    pub cold: bool,
    pub entry: f64,
    signals: [usize; 7],
    owner: usize,
}

// The UI thread holds the mutex only while it can answer. Windows can
// take seconds to tear down a graphics process after its last window closes.
impl Host {
    pub fn start() -> Option<Self> {
        let entry = pc::age();
        let arg = std::env::args().nth(1).unwrap_or_default();
        #[cfg(test)]
        let arg = std::env::var("PC_MAP_TEST_PAGE").unwrap_or(arg);
        let practice = std::env::var_os("PC_MAP_PRACTICE").is_some_and(|v| v == "launch");
        let test = practice || matches!(arg.as_str(), "time-window" | "time-click" | "time-open" | "time-library" | "time-minimize" | "time-quit" | "time-rows");
        let page = Page::from_arg(&arg);
        let cold = arg == "time-window";
        // SAFETY: only this thread attaches to a new desktop. No switch or input injection.
        unsafe {
            if test {
                use windows::Win32::System::StationsAndDesktops::*;
                let name = if practice { windows::core::w!("PcMapPractice") } else { windows::core::w!("PcMapTiming") };
                let d = CreateDesktopW(name, None, None, DESKTOP_CONTROL_FLAGS(0), 0x000f01ff, None).expect("hidden desktop");
                SetThreadDesktop(d).expect("attach to the hidden desktop");
            }
            let prefix = if practice { "Practice" } else if cold { "Cold" } else if test { "Timing" } else { "Window" };
            // A test's processes only meet each other.
            #[cfg(test)]
            let prefix = &std::env::var(launches::NAME).unwrap_or(prefix.into());
            let name = HSTRING::from(format!("Local\\RockerPublicMap {prefix} owner"));
            let owner = CreateMutexW(None, false, &name).expect("window ownership");
            let exists = match WaitForSingleObject(owner, 0) {
                WAIT_OBJECT_0 | WAIT_ABANDONED => false,
                WAIT_TIMEOUT => true,
                _ => panic!("window ownership unavailable"),
            };
            let signals = std::array::from_fn(|i| {
                let name = HSTRING::from(format!("Local\\RockerPublicMap {prefix} {i}"));
                let h = if i == 1 && !HAS_LIBRARY || (i == 2 || i == 3) && !test {
                    CreateEventW(None, false, false, None)
                } else {
                    CreateEventW(None, false, false, &name)
                }.expect("window event");
                h.0 as usize
            });
            let host = Self { test, practice, page, cold, entry, signals, owner: owner.0 as usize };
            let quit = arg == "time-quit";
            if exists {
                if arg == "time-click" || cold { return None }
                let action = if quit { 3 } else if arg == "time-minimize" { 2 } else { page as usize };
                let opening = !matches!(action, 2 | 3);
                let direct = opening && (!test || practice);
                let _turn = if direct {
                    let name = HSTRING::from(format!("Local\\RockerPublicMap {prefix} turn"));
                    let turn = CreateMutexW(None, false, &name).expect("launch turn");
                    if !matches!(WaitForSingleObject(turn, 6 * ANSWER), WAIT_OBJECT_0 | WAIT_ABANDONED) {
                        let _ = CloseHandle(turn);
                        return None
                    }
                    Some(Turn(turn))
                } else { None };
                if opening {
                    if let Some((_, pid)) = shown(None) { let _ = AllowSetForegroundWindow(pid); }
                }
                let ack = HANDLE(signals[4] as _);
                if direct { ResetEvent(ack).expect("reset window reply"); }
                SetEvent(HANDLE(signals[action] as _)).expect("wake the map");
                if test && !quit && !practice {
                    assert_eq!(WaitForSingleObject(HANDLE(signals[4] as _), 10000), WAIT_OBJECT_0);
                    save::note(&format!("{arg} after {:.1} ms, entry {entry:.1} ms", pc::age()));
                }
                if !direct { return None }
                // Either the window handled the request, or it closed while
                // we launched. In the latter case this thread now owns it.
                let mut tries = 0;
                let waited = loop {
                    // If the window answered and then closed, the answer wins.
                    let w = WaitForMultipleObjects(&[ack, owner], false, ANSWER);
                    tries += 1;
                    // With no window in sight it's still starting, or still ending. Giving up then would show him nothing.
                    if w != WAIT_TIMEOUT || tries == 6 || shown(None).is_some() { break w }
                };
                if waited.0 != WAIT_OBJECT_0.0 + 1 && waited.0 != WAIT_ABANDONED.0 + 1 { return None }
                let _ = ResetEvent(HANDLE(signals[action] as _));
            }
            if quit { return None }
            assert!(!matches!(arg.as_str(), "time-open" | "time-minimize" | "time-library"), "no test host");
            Some(host)
        }
    }

    pub fn prefix(&self) -> &'static str { if self.practice { "Practice" } else if self.cold { "Cold" } else if self.test { "Timing" } else { "Window" } }

    pub fn listen(self, send: impl Fn(Request) + Send + 'static) -> std::thread::JoinHandle<()> {
        std::thread::Builder::new().name("window requests".into()).spawn(move || {
            let [open, library, minimize, quit, _, roadmap, calendar] = self.signals.map(|v| HANDLE(v as _));
            loop {
                // SAFETY: the six request handles remain valid until exit.
                let index = unsafe { WaitForMultipleObjects(&[open, library, minimize, quit, roadmap, calendar], false, INFINITE) }.0;
                match index {
                    0 => send(Request::Open(Page::Map)),
                    1 => send(Request::Open(Page::Library)),
                    2 if self.test => send(Request::Minimize),
                    3 if self.test => { send(Request::Quit); return }
                    4 => send(Request::Open(Page::Roadmap)),
                    5 => send(Request::Open(Page::Calendar)),
                    _ => return,
                }
            }
        }).expect("a thread")
    }

    pub fn ack(self) {
        // SAFETY: only the UI thread acknowledges a delivered request.
        unsafe { SetEvent(HANDLE(self.signals[4] as _)).expect("acknowledge frame") }
    }

    pub fn close(self, listener: std::thread::JoinHandle<()>) {
        // SAFETY: called once on the owning UI thread. Stop waiting before
        // closing any event handle. Another launch may own its own handles.
        unsafe {
            let _ = SetEvent(HANDLE(self.signals[3] as _));
            let _ = listener.join();
            for h in self.signals { let _ = CloseHandle(HANDLE(h as _)); }
            let owner = HANDLE(self.owner as _);
            let _ = ReleaseMutex(owner);
            let _ = CloseHandle(owner);
        }
    }
}

/// The map's window, of one process or of any, and the process. The picture that stands in for it has the same name, so its
/// kind counts as well. A map that's still ending keeps a hidden one just like it, so the first one found may not be it.
fn find(of: Option<u32>, seen: bool) -> Option<(HWND, u32)> {
    let (name, mut last) = (HSTRING::from(crate::NAME), None);
    // SAFETY: these only ask Windows about windows, and one that's gone just gives no.
    unsafe {
        while let Ok(h) = FindWindowExW(None, last, windows::core::w!("Window Class"), &name) {
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid != 0 && of.is_none_or(|p| p == pid) && (!seen || IsWindowVisible(h).as_bool()) { return Some((h, pid)) }
            last = Some(h);
        }
    }
    None
}
/// One that's in sight or minimized.
fn shown(of: Option<u32>) -> Option<(HWND, u32)> { find(of, true) }
/// This process's own, in sight or not.
pub(crate) fn map_window() -> Option<HWND> { find(Some(std::process::id()), false).map(|w| w.0) }

pub fn front() {
    // SAFETY: limit show and foreground requests to this process's own top-level window.
    unsafe {
        if let Some((h, _)) = shown(Some(std::process::id())) {
            if IsIconic(h).as_bool() { let _ = ShowWindow(h, SW_RESTORE); }
            let _ = SetForegroundWindow(h);
        }
    }
}

pub fn is_front() -> bool {
    // SAFETY: comparison only, on the isolated practice desktop.
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
        pid == std::process::id()
    }
}

pub fn presented() {
    // SAFETY: called from a queued callback after the renderer returned from present.
    unsafe {
        let h = map_window().expect("test window");
        assert!(IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool());
        #[link(name = "dwmapi")]
        unsafe extern "system" { fn DwmFlush() -> windows::core::HRESULT; }
        DwmFlush().ok().expect("compositor flush");
    }
}

/// Clicks the Library's rows on the hidden desktop with real window messages and no pointer, as `time-rows LIST X Y NEXT`
/// says for each list: its page and place, a row in it, and how far down the next row is. A slow pair picks, two quick
/// clicks on two rows pick the second, and a quick pair opens. Each runs three times.
pub fn rows(ui: slint::Weak<crate::Main>) {
    use slint::{ComponentHandle, Global};
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
    // A new thread starts on his desktop, so it's told which one this window is on.
    // SAFETY: the desktop stays open as long as the window's thread.
    let desk = unsafe { windows::Win32::System::StationsAndDesktops::GetThreadDesktop(windows::Win32::System::Threading::GetCurrentThreadId()) }.expect("this desktop").0 as usize;
    let steps: Vec<i32> = std::env::args().skip(2).filter_map(|a| a.parse().ok()).collect();
    std::thread::Builder::new().name("row timing".into()).spawn(move || {
        // SAFETY: this thread has no window yet.
        unsafe { windows::Win32::System::StationsAndDesktops::SetThreadDesktop(windows::Win32::System::StationsAndDesktops::HDESK(desk as _)) }.expect("the hidden desktop");
        let ask = |go: Option<i32>| {
            let (tx, rx) = std::sync::mpsc::channel();
            let _ = ui.upgrade_in_event_loop(move |ui| {
                let b = crate::Books::get(&ui);
                if let Some(p) = go { b.invoke_go(p); ui.window().request_redraw() }
                let s = ui.window().size();
                let _ = tx.send((b.get_page(), b.get_picked(), crate::library::ready(), s.width, s.height));
            });
            rx.recv().expect("the window's answer")
        };
        let wait = |ms| std::thread::sleep(std::time::Duration::from_millis(ms));
        while !ask(None).2 { wait(50) }
        // SAFETY: this window is on the hidden desktop, made by this process.
        let (h, soon) = unsafe {
            let found = map_window().expect("test window");
            (found.0 as usize, GetDoubleClickTime() as u64)
        };
        let click = |x: i32, y: i32| unsafe {
            let (h, at) = (HWND(h as _), LPARAM((y as isize) << 16 | x as isize));
            PostMessageW(Some(h), WM_LBUTTONDOWN, WPARAM(1), at).unwrap();
            wait(25);
            PostMessageW(Some(h), WM_LBUTTONUP, WPARAM(0), at).unwrap();
        };
        save::note(&format!("rows: window {} x {}, a pair is within {soon} ms", ask(None).3, ask(None).4));
        for s in steps.chunks_exact(4) {
            let [page, x, y, next] = [s[0], s[1], s[2], s[3]];
            for round in 1..=3 {
                ask(Some(page)); wait(400);
                click(x, y); wait(300);
                let one = ask(None);
                wait(soon + 200); click(x, y); wait(300);
                let slow = ask(None);
                wait(soon + 200); click(x, y); wait(90); click(x, y + next); wait(300);
                let two = ask(None);
                wait(soon + 200); click(x, y); wait(90); click(x, y); wait(500);
                let pair = ask(None);
                let ok = [one.0 == page && one.1 >= 0, slow.0 == page && slow.1 == one.1, two.0 == page && two.1 != one.1, pair.0 == 2 && pair.1 == one.1];
                save::note(&format!("page {page} at {x},{y} round {round}: first {}, slow pair {}, two rows {}, quick pair {}", ok[0], ok[1], ok[2], ok[3]));
            }
        }
        std::process::exit(0)
    }).expect("a thread");
}

/// Post only to our own hidden test window. No mouse motion or desktop input.
pub fn click(ui: &crate::Main, app: &crate::app::App) -> (u32, isize) {
    use slint::ComponentHandle;
    let side = ui.get_side() * ui.window().scale_factor();
    let (i, p) = app.tree.shown.iter().copied().filter_map(|i| {
        let n = &app.tree.nodes[i as usize];
        if n.what != crate::tree::What::Project || app.picked == Some(i) { return None }
        let r = n.r;
        let p = app.hand.cam.to_screen(crate::Point::new(r.x + r.w / 2., r.y + r.h / 2.));
        (p.x > 10. && p.x < app.size.0 - 10. && p.y > 100. && p.y < app.size.1 - 80.).then_some((i, p))
    }).next().expect("a visible sample project");
    let pos = ((p.y.round() as isize) << 16) | (side + p.x).round() as isize;
    post_click(pos);
    (i, pos)
}

pub fn post_click(at: isize) {
    use windows::Win32::Foundation::{WPARAM, LPARAM};
    let pos = LPARAM(at);
    // SAFETY: the test caller attached to PcMapTiming before making this window.
    unsafe {
        let h = map_window().expect("test window");
        PostMessageW(Some(h), WM_LBUTTONDOWN, WPARAM(1), pos).unwrap();
        PostMessageW(Some(h), WM_LBUTTONUP, WPARAM(0), pos).unwrap();
    }
}

/// Launches of the map as real processes, with a plain window of its name on the hidden practice desktop and no graphics.
#[cfg(test)]
mod launches {
    use super::*;
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use std::io::{BufRead, BufReader, Write};
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    pub const NAME: &str = "PC_MAP_LAUNCHES";
    const WINDOW: &str = "PC_MAP_LAUNCHES_WINDOW";

    /// One launched map. It does what it's told on its input, and says what happened.
    struct Launched { process: Child, said: mpsc::Receiver<String>, at: Instant }
    impl Launched {
        fn new(test: &str, window: &str) -> Self {
            let (window, page) = window.split_once(' ').unwrap_or((window, ""));
            let mut process = Command::new(std::env::current_exe().unwrap())
                .env("PC_MAP_TEST_PAGE", page)
                .args(["--exact", &format!("ready::launches::{test}"), "--nocapture"]).creation_flags(0x08000000)
                .env(NAME, format!("Test {} {test}", std::process::id())).env(WINDOW, window).env("PC_MAP_PRACTICE", "launch")
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
            let (to, said) = mpsc::channel();
            let out = BufReader::new(process.stdout.take().unwrap());
            std::thread::spawn(move || for l in out.lines().map_while(Result::ok) {
                if let Some((_, l)) = l.split_once("map: ") && to.send(l.to_string()).is_err() { return }
            });
            Self { process, said, at: Instant::now() }
        }
        fn tell(&mut self, what: &str) { writeln!(self.process.stdin.as_mut().unwrap(), "{what}").unwrap() }
        fn says(&self) -> String { self.said.recv_timeout(Duration::from_secs(30)).unwrap_or("nothing in 30 s".into()) }
        fn alive(&mut self) -> bool { self.process.try_wait().unwrap().is_none() }
    }
    impl Drop for Launched { fn drop(&mut self) { let _ = self.process.kill(); let _ = self.process.wait(); } }

    /// Whether this is the test itself. A launched process never comes back from here.
    fn parent() -> bool {
        if std::env::var_os(NAME).is_none() { return true }
        let say = |s: &str| { println!("map: {s}"); std::io::stdout().flush().unwrap() };
        let window = std::env::var(WINDOW).unwrap();
        if window == "caller" { say("calling") }
        let Some(host) = Host::start() else { say("not mine"); std::process::exit(0) };
        if window == "starting" {
            say("starting");
            assert_eq!(std::io::stdin().lines().next().unwrap().unwrap(), "listen");
        }
        let look = match window.as_str() { "minimized" => WS_VISIBLE | WS_MINIMIZE, "hidden" | "starting" | "caller" => WINDOW_STYLE(0), w => panic!("{w}") };
        // SAFETY: passes on what it was given.
        unsafe extern "system" fn plain(h: HWND, m: u32, a: WPARAM, b: LPARAM) -> LRESULT { unsafe { DefWindowProcW(h, m, a, b) } }
        let class = windows::core::w!("Window Class");
        // SAFETY: a plain window of this thread and of the map's kind, on the hidden desktop it was just attached to.
        let h = unsafe { assert_ne!(RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(plain), lpszClassName: class, ..Default::default() }), 0); CreateWindowExW(WINDOW_EX_STYLE(0), class, &HSTRING::from(crate::NAME), WS_OVERLAPPEDWINDOW | look, 0, 0, 400, 300, None, None, None, None) }.unwrap();
        let (tx, rx) = mpsc::channel();
        let asked = tx.clone();
        let mut listener = Some(host.listen(move |r| if let Request::Open(page) = r { let _ = asked.send(format!("open {page:?}")); }));
        std::thread::spawn(move || { for l in std::io::stdin().lines().map_while(Result::ok) { let _ = tx.send(l); } std::process::exit(0) });
        if host.page == Page::Map { say("open") } else { say(&format!("{:?}", host.page)) }
        while let Ok(what) = rx.recv() {
            match what.as_str() {
                // SAFETY: it only asks about this thread's own window.
                "open Roadmap" | "open Calendar" | "open Library" => { host.ack(); say(&what) }
                "open Map" => { front(); host.ack(); say(if unsafe { IsIconic(h) }.as_bool() { "asked for, still minimized" } else { "asked for, in sight" }) }
                // It lets go as the map does, and then the process stays, as a graphics driver can make it.
                "close" => { save::over(); host.close(listener.take().unwrap()); say("closed") }
                // It answers nobody until it's told to close.
                "hang" => { say("hanging"); while rx.recv().unwrap() != "close" {} save::over(); host.close(listener.take().unwrap()); say("closed") }
                w => panic!("{w}"),
            }
        }
        std::process::exit(0)
    }

    #[test]
    fn roadmap_and_calendar_start_and_reuse_one_window() {
        if !parent() { return }
        let launch = |w| Launched::new("roadmap_and_calendar_start_and_reuse_one_window", w);
        for (first, expected) in [("hidden --calendar", "Calendar"), ("hidden --roadmap", "Roadmap")] {
            let mut owner = launch(first);
            assert_eq!(owner.says(), expected);
            for (arg, page) in [("hidden --library", "open Library"), ("hidden --roadmap", "open Roadmap"),
                                ("hidden --calendar", "open Calendar"), ("hidden", "asked for, in sight")] {
                let caller = launch(arg);
                assert_eq!(owner.says(), page);
                assert_eq!(caller.says(), "not mine");
                assert!(owner.alive());
            }
            owner.tell("close");
            assert_eq!(owner.says(), "closed");
        }
    }

    #[test]
    fn it_opens_while_the_last_one_is_still_ending() {
        if !parent() { return }
        let new = |window| Launched::new("it_opens_while_the_last_one_is_still_ending", window);
        let mut old = new("hidden");
        assert_eq!(old.says(), "open");
        old.tell("close");
        assert_eq!(old.says(), "closed");
        let mut now = new("minimized");
        assert_eq!(now.says(), "open");
        println!("open {:.0} ms after the launch, with the old one still there", now.at.elapsed().as_secs_f64() * 1e3);
        assert!(old.alive());
        // One more launch brings the new one up. The old one's hidden window has the same name.
        let third = new("hidden");
        assert_eq!(now.says(), "asked for, in sight");
        assert_eq!(third.says(), "not mine");
        assert!(old.alive() && now.alive());
    }

    #[test]
    fn two_launches_during_startup_stay_closed_after_a_close() {
        if !parent() { return }
        let new = |window| Launched::new("two_launches_during_startup_stay_closed_after_a_close", window);
        let mut old = new("starting");
        assert_eq!(old.says(), "starting");
        // Both call the actual launcher before the first window starts listening.
        let two = [new("caller"), new("caller")];
        for launch in &two { assert_eq!(launch.says(), "calling") }
        std::thread::sleep(Duration::from_millis(150));
        old.tell("listen");
        assert_eq!(old.says(), "open");
        assert_eq!(old.says(), "asked for, in sight");
        let second = old.said.recv_timeout(Duration::from_millis(500)).ok();
        old.tell("close");
        assert_eq!(old.says(), "closed");
        let results = [two[0].says(), two[1].says()];
        println!("second request {second:?}, after closing {results:?}");
        assert_eq!(results, ["not mine", "not mine"]);
        assert_eq!(second.as_deref(), Some("asked for, in sight"));
    }

    #[test]
    fn it_waits_for_one_thats_slow_to_let_go() {
        if !parent() { return }
        let new = |window| Launched::new("it_waits_for_one_thats_slow_to_let_go", window);
        let mut old = new("hidden");
        assert_eq!(old.says(), "open");
        old.tell("hang");
        assert_eq!(old.says(), "hanging");
        // He presses twice, because nothing shows yet.
        let two = [new("minimized"), new("minimized")];
        let early = two[0].said.recv_timeout(Duration::from_millis(ANSWER as u64 * 7 / 2)).or(two[1].said.try_recv().map_err(|_| mpsc::RecvTimeoutError::Timeout));
        assert!(early.is_err(), "while the old one still had the map: {early:?}");
        old.tell("close");
        assert_eq!(old.says(), "closed");
        let at = Instant::now();
        let mut said = [two[0].says(), two[1].says()];
        println!("both settled {:.0} ms after the old one let go", at.elapsed().as_secs_f64() * 1e3);
        said.sort();
        assert_eq!(said, ["not mine", "open"], "one map opens, and the other launch ends");
    }

    /// Whatever moment a launch comes in, he ends with a map: the old one answered, or a new one opened.
    #[test]
    fn a_launch_while_it_closes_is_never_lost() {
        if !parent() { return }
        let new = |window| Launched::new("a_launch_while_it_closes_is_never_lost", window);
        let mut seen = [0, 0];
        // The last one is long after, so both ends are tried on a slow PC too.
        for wait in (0..40).map(|n| n % 20 * 2).chain([2000]) {
            let mut old = new("hidden");
            assert_eq!(old.says(), "open");
            // It isn't waited for, so the closing falls before, while, and after it asks.
            let launch = new("caller");
            std::thread::sleep(Duration::from_millis(wait));
            old.tell("close");
            let answered = old.says() == "asked for, in sight";
            if answered { assert_eq!(old.says(), "closed") }
            assert_eq!(launch.says(), "calling");
            let end = launch.says();
            assert_eq!(end, if answered { "not mine" } else { "open" }, "closed {wait} ms after the launch");
            seen[answered as usize] += 1;
        }
        println!("opened anew {}, answered by the old one {}", seen[0], seen[1]);
        assert!(seen[0] > 0 && seen[1] > 0, "it has to try both: {seen:?}");
    }

    #[test]
    fn three_at_once_bring_up_a_minimized_one() {
        if !parent() { return }
        let new = |window| Launched::new("three_at_once_bring_up_a_minimized_one", window);
        let mut old = new("minimized");
        assert_eq!(old.says(), "open");
        let three = [new("caller"), new("caller"), new("caller")];
        for _ in 0..3 { assert_eq!(old.says(), "asked for, in sight") }
        for l in &three { assert_eq!([l.says(), l.says()], ["calling", "not mine"]) }
        old.tell("close");
        assert_eq!(old.says(), "closed");
        assert!(three.iter().all(|l| l.said.try_recv().is_err()));
    }

    #[test]
    fn the_first_one_dying_before_it_answers_leaves_one_map() {
        if !parent() { return }
        let new = |window| Launched::new("the_first_one_dying_before_it_answers_leaves_one_map", window);
        let mut old = new("starting");
        assert_eq!(old.says(), "starting");
        let three = [new("caller"), new("caller"), new("caller")];
        for l in &three { assert_eq!(l.says(), "calling") }
        std::thread::sleep(Duration::from_millis(150));
        old.process.kill().unwrap();
        let mut ends = three.iter().map(|l| l.says()).collect::<Vec<_>>();
        let map = ends.iter().position(|e| e == "open").expect("a map opens");
        for _ in 0..2 { assert_eq!(three[map].says(), "asked for, in sight") }
        ends.sort();
        assert_eq!(ends, ["not mine", "not mine", "open"]);
    }

    #[test]
    fn a_launch_dying_in_its_turn_lets_the_next_one_in() {
        if !parent() { return }
        let new = |window| Launched::new("a_launch_dying_in_its_turn_lets_the_next_one_in", window);
        let mut old = new("hidden");
        assert_eq!(old.says(), "open");
        old.tell("hang");
        assert_eq!(old.says(), "hanging");
        let mut first = new("caller");
        assert_eq!(first.says(), "calling");
        std::thread::sleep(Duration::from_millis(200));
        let next = new("caller");
        assert_eq!(next.says(), "calling");
        std::thread::sleep(Duration::from_millis(200));
        first.process.kill().unwrap();
        old.tell("close");
        assert_eq!(old.says(), "closed");
        assert_eq!(next.says(), "open");
    }
}
