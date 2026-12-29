//! Tries the shortcut, the sign, and the window that takes a new key. Desk Control doesn't use this.
//!
//!     try-extras shots FOLDER   each sign, and that window, drawn into memory at three sizes
//!     try-extras walk           the real windows on a desktop nobody can see, with made-up microphones
//!     try-extras first          only the first sign, in half a second, to run many times
//!     try-extras cost           what it takes while it waits. It runs on his own desktop, because Windows says a hidden
//!                               one has a full-screen game in front. No window, and nothing is pressed
//!
//! It never reaches a real microphone, presses a real key, or plays a sound. The shortcut it takes is Ctrl+Alt+Shift+F24,
//! a key no keyboard here has.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use desk_mic::extras::brain::{Brain, Do, Sign};
use desk_mic::extras::pick::{self, What};
use desk_mic::extras::{Extras, sign};
use desk_mic::{App, Link, Mic, Now, State};
use desk_search::stage::Screen;
use slint::ComponentHandle;
use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter, WindowEvent};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2};
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::System::Threading::*;
use windows::Win32::System::WindowsProgramming::QueryProcessCycleTime;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, PWSTR, w};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["shots", folder] => shots(Path::new(folder)),
        ["walk"] => return ExitCode::from(hidden("walk")),
        ["cost"] => cost(),
        ["first"] => return ExitCode::from(hidden("first")),
        ["inside", what, said] => return ExitCode::from(walk(Path::new(said), what == "first")),
        _ => {
            eprintln!("try-extras shots FOLDER | walk | first | cost");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}

fn made(muted: bool, apps: &[(&str, State)]) -> Now {
    let mic = Mic { id: "a".into(), name: "Microphone".into(), by: "Realtek(R) Audio".into(), link: Link::BuiltIn, muted: Some(muted), mutes_itself: Some(true), undone: None };
    let apps = apps.iter().map(|(n, s)| App { key: n.to_string(), name: n.to_string(), program: None, state: *s, since: None, on: vec!["a".into()], shared: false }).collect();
    Now { mics: vec![mic], apps, mute_all: muted, ..Default::default() }
}

/// The real signs, from the real brain.
fn signs() -> Vec<(&'static str, Sign)> {
    let brain = || {
        let mut b = Brain::default();
        (b.keys, b.talk_key) = ("Ctrl+Alt+M".into(), "Mouse back".into());
        b
    };
    let first = |all: Vec<Do>| all.into_iter().find_map(|d| if let Do::Sign(s) = d { Some(s) } else { None }).expect("a sign");
    let turn = |was: Now, now: Now| {
        let mut b = brain();
        b.changed(&was);
        b.pressed(Instant::now());
        first(b.changed(&now))
    };
    let two = [("EA SPORTS FC", State::Listening), ("Discord", State::Listening)];
    let mut undone = made(true, &[]);
    (undone.mics[0].muted, undone.mics[0].undone) = (Some(false), Some(std::time::SystemTime::now()));
    let quiet = |was: Now, now: Now| {
        let mut b = brain();
        b.changed(&was);
        first(b.changed(&now))
    };
    let failed = {
        let mut b = brain();
        b.changed(&made(false, &two));
        let at = Instant::now();
        b.pressed(at);
        first(b.tick(at + Duration::from_secs(1)))
    };
    let talk = {
        let mut b = brain();
        b.changed(&made(true, &[]));
        b.set_talk(true);
        b.pressed(Instant::now());
        first(b.pressed(Instant::now()))
    };
    vec![
        ("muted", turn(made(false, &two), made(true, &two))),
        ("on-nobody", turn(made(true, &[]), made(false, &[]))),
        ("on-one", turn(made(true, &two[1..]), made(false, &two[1..]))),
        ("on-two", turn(made(true, &two), made(false, &two))),
        ("undone", quiet(made(true, &[]), undone)),
        ("talking-while-muted", quiet(made(true, &[("T3 Code", State::Open)]), made(true, &[("T3 Code", State::Listening)]))),
        ("failed", failed),
        ("push-to-talk", talk),
    ]
}

struct Off(Instant);

thread_local! {
    static SCALE: Cell<f32> = const { Cell::new(1.0) };
    static LAST: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
}

impl Platform for Off {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        let w = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        w.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: SCALE.get() });
        LAST.with(|l| *l.borrow_mut() = Some(w.clone()));
        Ok(w)
    }
    fn duration_since_start(&self) -> Duration {
        self.0.elapsed()
    }
}

fn save(folder: &Path, name: &str, [w, h]: [usize; 2], rgb: Vec<u8>) {
    let head = format!("P6\n{w} {h}\n255\n");
    std::fs::write(folder.join(format!("{name}.ppm")), [head.as_bytes(), &rgb].concat()).expect("saved");
}

/// The window that was just made, drawn at the size the program gave it.
fn draw(size: [u32; 2]) -> ([usize; 2], Vec<u8>) {
    let window = LAST.with(|l| l.borrow_mut().take()).expect("the window's own");
    window.set_size(slint::PhysicalSize::new(size[0], size[1]));
    let [w, h] = size.map(|v| v as usize);
    let mut px = vec![PremultipliedRgbaColor::default(); w * h];
    for _ in 0..3 {
        slint::platform::update_timers_and_animations();
        window.request_redraw();
        window.draw_if_needed(|r| drop(r.render(&mut px, w)));
    }
    ([w, h], px.iter().flat_map(|p| [p.red, p.green, p.blue]).collect())
}

fn shots(folder: &Path) {
    std::fs::create_dir_all(folder).expect("the folder");
    slint::platform::set_platform(Box::new(Off(Instant::now()))).expect("only one platform");
    for (size, scale) in [([1920, 1080], 1.0), ([2560, 1440], 1.0), ([2560, 1440], 1.5)] {
        SCALE.set(scale);
        let screen = Screen { at: [0, 0], size, work_bottom: size[1] - 48, scale };
        let mut at = Default::default();
        for (name, one) in signs() {
            let win;
            (win, _, at) = sign::make(&one, screen).expect("the sign");
            win.show().expect("shown");
            let (size_is, px) = draw(at);
            save(folder, &format!("{name}-{}-{}", size[0], (scale * 100.0) as u32), size_is, px);
        }
        for (name, what, now, trouble) in [("pick-shortcut", What::Shortcut, "Ctrl+Alt+M", ""), ("pick-talk", What::TalkKey, "Mouse back", ""), ("pick-no", What::Shortcut, "Ctrl+Alt+M", "Ctrl+C would stop working in every other program. Add Ctrl and Alt")] {
            let win = pick::make(what, now, screen, |_, s| at = s).expect("the window");
            win.set_trouble(trouble.into());
            win.show().expect("shown");
            let (size_is, px) = draw(at);
            save(folder, &format!("{name}-{}-{}", size[0], (scale * 100.0) as u32), size_is, px);
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Run this again on a desktop nobody can see, and print what it says. As ../../../search does.
fn hidden(what: &str) -> u8 {
    let name = format!("desk-mic-extras-{}", std::process::id());
    let said = std::env::temp_dir().join(format!("{name}.txt"));
    let line = format!("\"{}\" inside {what} \"{}\"", std::env::current_exe().unwrap().display(), said.display());
    let (mut line, mut desktop) = (wide(&line), wide(&name));
    let mut code = 1;
    unsafe {
        let d = CreateDesktopW(PCWSTR(desktop.as_ptr()), None, None, DESKTOP_CONTROL_FLAGS(0), GENERIC_ALL.0, None).expect("a hidden desktop");
        let start = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, lpDesktop: PWSTR(desktop.as_mut_ptr()), ..Default::default() };
        let mut p = PROCESS_INFORMATION::default();
        CreateProcessW(None, Some(PWSTR(line.as_mut_ptr())), None, None, false, CREATE_NO_WINDOW, None, None, &start, &mut p).expect("itself again");
        if WaitForSingleObject(p.hProcess, 60_000) != WAIT_OBJECT_0 {
            println!("it took too long, so it was stopped");
            let _ = TerminateProcess(p.hProcess, 1);
        }
        let _ = GetExitCodeProcess(p.hProcess, &mut code);
        let _ = (CloseHandle(p.hThread), CloseHandle(p.hProcess), CloseDesktop(d));
    }
    print!("{}", std::fs::read_to_string(&said).unwrap_or_default());
    let _ = std::fs::remove_file(&said);
    code as u8
}

fn find(title: PCWSTR) -> Option<HWND> {
    unsafe { FindWindowW(None, title) }.ok().filter(|w| unsafe { IsWindowVisible(*w) }.as_bool())
}

fn until(most: Duration, mut what: impl FnMut() -> bool) -> Option<Duration> {
    let from = Instant::now();
    while !what() {
        if from.elapsed() > most {
            return None;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    Some(from.elapsed())
}

/// How many different colours the window has really drawn. None when it isn't mostly the panel's own colour: a window that
/// hasn't drawn on a hidden desktop holds a piece of the real screen, and that has colours too.
fn colours(w: HWND) -> usize {
    let (_, _, px) = pixels(w);
    let mut all = std::collections::HashMap::new();
    px.chunks(3).for_each(|p| *all.entry(p).or_insert(0) += 1);
    let p = rocker_theme::now().colours.panel;
    let ours = all.iter().max_by_key(|a| a.1).is_some_and(|(most, _)| most.iter().zip([p.0, p.1, p.2]).all(|(a, b)| a.abs_diff(b) < 4));
    if ours { all.len() } else { 0 }
}

/// What the window really shows. Only ever counted, and never saved, because of what it can hold.
fn pixels(w: HWND) -> (usize, usize, Vec<u8>) {
    unsafe {
        let mut r = RECT::default();
        let _ = GetClientRect(w, &mut r);
        let from = GetDC(Some(w));
        let to = CreateCompatibleDC(Some(from));
        let bits = CreateCompatibleBitmap(from, r.right, r.bottom);
        let old = SelectObject(to, bits.into());
        let _ = BitBlt(to, 0, 0, r.right, r.bottom, Some(from), 0, 0, SRCCOPY);
        let px = (0..r.bottom).flat_map(|y| (0..r.right).map(move |x| (x, y))).flat_map(|(x, y)| GetPixel(to, x, y).0.to_le_bytes().into_iter().take(3)).collect();
        SelectObject(to, old);
        let _ = (DeleteObject(bits.into()), DeleteDC(to), ReleaseDC(Some(w), from));
        (r.right as usize, r.bottom as usize, px)
    }
}

fn memory() -> f64 {
    let mut m = PROCESS_MEMORY_COUNTERS_EX2 { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
    let _ = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut m as *mut _ as *mut _, m.cb) };
    m.PrivateUsage as f64 / 1048576.0
}

/// Millions of processor cycles in this many seconds. One core here has about 4,000 million in each.
fn cycles(seconds: u64) -> f64 {
    let read = || {
        let mut c = 0;
        let _ = unsafe { QueryProcessCycleTime(GetCurrentProcess(), &mut c) };
        c
    };
    let before = read();
    std::thread::sleep(Duration::from_secs(seconds));
    (read() - before) as f64 / 1e6
}

fn cost() {
    let home = std::env::temp_dir().join(format!("desk-mic-extras-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("mic-extras.txt"), "shortcut: Ctrl+Alt+Shift+F24\nsign: off\nsound: off\n").unwrap();
    let empty = memory();
    let extras = Extras::start(Arc::new(|_: &str| {}), &home, |_| {}).expect("started");
    extras.changed(&made(true, &[]));
    std::thread::sleep(Duration::from_millis(100));
    println!("in front: {:?}", unsafe { windows::Win32::UI::Shell::SHQueryUserNotificationState() });
    println!("waiting for the shortcut: {:.1} million cycles in 10 s, {:.2} MB", cycles(10), memory() - empty);
    extras.set(desk_mic::extras::Settings { talk: true, ..extras.settings() }).expect("on");
    std::thread::sleep(Duration::from_millis(100));
    println!("push to talk on: {:.1} million cycles in 10 s", cycles(10));
    drop(extras);
    let _ = std::fs::remove_dir_all(&home);
}

fn walk(said: &Path, only_first: bool) -> u8 {
    let out = RefCell::new((String::new(), true));
    let check = |what: &str, ok: bool, more: String| {
        let mut o = out.borrow_mut();
        o.0 += &format!("{} {what}{}{more}\n", if ok { "ok    " } else { "FAILED" }, if more.is_empty() { "" } else { ": " });
        o.1 &= ok;
    };
    const SIGN: PCWSTR = w!("Rocker microphone sign");
    let home = std::env::temp_dir().join(format!("desk-mic-extras-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    // Sounds are off, so nothing is ever played.
    std::fs::write(home.join("mic-extras.txt"), "shortcut: Ctrl+Alt+Shift+F24\nsound: off\n").unwrap();
    let empty = memory();
    let (tell, asked) = channel();
    let log = Arc::new(Mutex::new(String::new()));
    let to = log.clone();
    let extras = Extras::start(Arc::new(move |l: &str| *to.lock().unwrap() += &format!("{l}\n")), &home, move |on| tell.send(on).unwrap_or(())).expect("started");
    extras.changed(&made(false, &[("Discord", State::Listening)]));
    let ready = until(Duration::from_secs(2), || !extras.keys().is_empty());
    check("the shortcut is ours", ready.is_some() && extras.keys() == "Ctrl+Alt+Shift+F24", extras.keys());
    check("nothing opens a window before it's pressed", find(SIGN).is_none(), format!("{:.1} MB for the thread", memory() - empty));

    let mut times = vec![];
    let seen_last = Cell::new(None);
    for (i, muted) in [true, false, true].into_iter().enumerate() {
        let from = Instant::now();
        extras.press_made();
        let got = asked.recv_timeout(Duration::from_secs(1));
        check("a press asks for the other one", got == Ok(muted), format!("{got:?} after {:.1} ms", from.elapsed().as_secs_f64() * 1000.0));
        check("no sign before it's read back", i > 0 || find(SIGN).is_none(), String::new());
        extras.changed(&made(muted, &[("Discord", State::Listening)]));
        // Decision (29 December 2026): the window is left alone for a moment before it's read. Reading its pixels while Windows
        // is still putting it up leaves it blank for good, so this test used to make the empty sign it was looking for.
        let there = until(Duration::from_millis(1200), || find(SIGN).is_some());
        times.push(from.elapsed().as_millis());
        std::thread::sleep(Duration::from_millis(150));
        let (mut seen, start) = (vec![], Instant::now());
        let up = there.and_then(|_| until(Duration::from_millis(800), || {
            let drawn = find(SIGN).map(colours);
            if seen_last.replace(drawn) != drawn {
                seen.push((start.elapsed().as_millis(), drawn));
            }
            drawn.is_some_and(|c| c > 10)
        }));
        check("the sign is up and drawn", up.is_some(), format!("{seen:?}"));
        if let Some(w) = find(SIGN) {
            let (mut r, mut its) = (RECT::default(), GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() });
            unsafe {
                let _ = GetWindowRect(w, &mut r);
                let _ = GetGUIThreadInfo(GetWindowThreadProcessId(w, None), &mut its);
            }
            check("it never became the active window", its.hwndActive != w && its.hwndFocus != w, String::new());
            let s = Screen::of(w);
            let off = (r.left + r.right) / 2 - (s.at[0] + s.size[0] / 2);
            check("it's in the middle", off.abs() <= 2 && r.right - r.left > 100, format!("{} by {}, {off} off the middle", r.right - r.left, r.bottom - r.top));
        }
        if only_first {
            drop(extras);
            let _ = std::fs::remove_dir_all(&home);
            let (text, ok) = out.into_inner();
            std::fs::write(said, text).unwrap();
            return !ok as u8;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    if let Some(w) = find(SIGN) {
        let style = WINDOW_EX_STYLE(unsafe { GetWindowLongPtrW(w, GWL_EXSTYLE) } as u32);
        for (name, one) in [("never takes the keyboard", WS_EX_NOACTIVATE), ("lets clicks through", WS_EX_TRANSPARENT), ("stays on top", WS_EX_TOPMOST)] {
            check(name, style.contains(one), String::new());
        }
        check("isn't in front", unsafe { GetForegroundWindow() } != w, String::new());
        let mut r = RECT::default();
        let _ = unsafe { GetWindowRect(w, &mut r) };
        check("is on the screen", r.top > 0 && r.left > 0 && r.right > r.left, format!("{} by {} at {}, {}", r.right - r.left, r.bottom - r.top, r.left, r.top));
        check("has drawn something", colours(w) > 10, format!("{} colours", colours(w)));
    } else {
        check("the sign is still up", false, String::new());
    }
    check("time from a press to the sign", true, format!("{times:?} ms, the first one with the toolkit starting"));
    let gone = until(Duration::from_secs(4), || find(SIGN).is_none());
    check("the sign goes by itself", gone.is_some(), format!("{gone:?}"));

    // Turning push to talk on asks which key, and closes on its own when nothing is chosen.
    check("a switch is kept", { extras.flip("sign"); !extras.settings().sign && std::fs::read_to_string(home.join("mic-extras.txt")).unwrap().contains("sign: off") }, String::new());
    extras.flip("talk");
    let picker = until(Duration::from_secs(3), || find(w!("Press the key to hold while you talk")).is_some());
    check("push to talk asks for its key first", picker.is_some() && !extras.settings().talk, String::new());
    if let Some(w) = find(w!("Press the key to hold while you talk")) {
        check("the shortcut is let go while it asks", extras.keys().is_empty(), String::new());
        // Straight to that window, so it isn't a key press anywhere else.
        let _ = unsafe { PostMessageW(Some(w), WM_KEYDOWN, WPARAM(0x7C), LPARAM(0x0064_0001)) };
        let on = until(Duration::from_secs(2), || extras.settings().talk);
        check("a key pressed there is the talk key", on.is_some() && extras.settings().talk_key == 0x7C, format!("{:?}", desk_mic::extras::shortcut::key_name(extras.settings().talk_key)));
        check("and the window closes", until(Duration::from_secs(2), || find(w!("Press the key to hold while you talk")).is_none()).is_some(), String::new());
        check("turning it on mutes", asked.recv_timeout(Duration::from_secs(1)) == Ok(true), String::new());
        extras.changed(&made(true, &[]));
        check("the shortcut is ours again", until(Duration::from_secs(1), || !extras.keys().is_empty()).is_some(), String::new());
    }
    extras.flip("talk");
    let from = Instant::now();
    drop(extras);
    check("it ends", from.elapsed() < Duration::from_millis(500), format!("{:?}", from.elapsed()));
    let log = log.lock().unwrap().clone();
    check("nothing failed in the log", !log.contains("FAILED"), format!("\n{log}"));
    let _ = std::fs::remove_dir_all(&home);
    let (text, ok) = out.into_inner();
    std::fs::write(said, text).unwrap();
    !ok as u8
}
