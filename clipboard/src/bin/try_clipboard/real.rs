//! The real window, on a desktop nobody can see, so nothing shows and nothing takes the keyboard. That desktop shares
//! his clipboard, so nothing here listens to it or puts anything on it: a stand-in writes down what would have been.

use std::io::Write;
use std::os::windows::process::CommandExt;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::channel;
use std::thread::sleep;
use std::time::{Duration, Instant};

use desk_clipboard::board::{Copied, Why};
use desk_clipboard::find::Look;
use desk_clipboard::win::{Hears, Listener};
use desk_clipboard::window::{self, OPENED, TYPED, Ui};
use desk_search::stage;
use slint::ComponentHandle;
use slint::platform::{Key, WindowEvent};
use windows::Win32::Foundation::*;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::System::Threading::*;
use windows::core::{PCWSTR, PWSTR};

use crate::made::World;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Run this program again on a hidden desktop, and print what it says.
pub fn hidden(args: &[String]) -> u8 {
    let name = format!("desk-clipboard-{}", std::process::id());
    let said = std::env::temp_dir().join(format!("{name}.txt"));
    let mut line = format!("\"{}\" inside \"{}\"", std::env::current_exe().unwrap().display(), said.display());
    args.iter().for_each(|a| line += &format!(" \"{a}\""));
    let (mut line, mut desktop) = (wide(&line), wide(&name));
    let mut code = 1;
    unsafe {
        let d = CreateDesktopW(PCWSTR(desktop.as_ptr()), None, None, DESKTOP_CONTROL_FLAGS(0), GENERIC_ALL.0, None).expect("a hidden desktop");
        let start = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, lpDesktop: PWSTR(desktop.as_mut_ptr()), ..Default::default() };
        let mut p = PROCESS_INFORMATION::default();
        CreateProcessW(None, Some(PWSTR(line.as_mut_ptr())), None, None, false, CREATE_NO_WINDOW, None, None, &start, &mut p).expect("itself again");
        if WaitForSingleObject(p.hProcess, 180_000) != WAIT_OBJECT_0 {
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

/// MB that only this program has: in memory now, and in all.
pub fn memory() -> (f64, f64) {
    let mut m = PROCESS_MEMORY_COUNTERS_EX2 { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
    unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut m as *mut _ as *mut _, m.cb).unwrap() };
    (m.PrivateWorkingSetSize as f64 / 1048576.0, m.PrivateUsage as f64 / 1048576.0)
}

/// Milliseconds of processor time so far.
pub fn processor() -> f64 {
    let (mut made, mut end, mut kernel, mut user) = Default::default();
    unsafe { GetProcessTimes(GetCurrentProcess(), &mut made, &mut end, &mut kernel, &mut user).unwrap() };
    let ms = |t: FILETIME| ((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64) as f64 / 10_000.0;
    ms(kernel) + ms(user)
}

/// Ask the open window something, on its own thread.
fn ask<T: Send + 'static>(job: impl FnOnce(&mut Ui) -> T + Send + 'static) -> Option<T> {
    let (say, hear) = channel();
    stage::run(move || window::with(|ui| drop(say.send(job(ui))))).unwrap();
    hear.recv_timeout(Duration::from_secs(5)).ok()
}

/// Press these one after another, and let go in the other order.
fn keys(all: Vec<slint::SharedString>) {
    stage::run(move || {
        // Not from inside `with`, because the key's own callback needs it.
        let mut w = None;
        window::with(|ui| w = Some(ui.win.clone_strong()));
        if let Some(w) = w {
            all.iter().for_each(|k| w.window().dispatch_event(WindowEvent::KeyPressed { text: k.clone() }));
            all.iter().rev().for_each(|k| w.window().dispatch_event(WindowEvent::KeyReleased { text: k.clone() }));
        }
    })
    .unwrap();
}

fn key(k: impl Into<slint::SharedString>) {
    keys(vec![k.into()]);
}

fn typing(text: &str) {
    text.chars().for_each(key);
}

fn until(most: Duration, what: impl Fn() -> bool) -> bool {
    let from = Instant::now();
    while !what() {
        if from.elapsed() > most {
            return false;
        }
        std::thread::yield_now();
    }
    true
}

fn is_open() -> bool {
    let (say, hear) = channel();
    stage::run(move || {
        let mut open = false;
        window::with(|_| open = true);
        let _ = say.send(open);
    })
    .unwrap();
    hear.recv_timeout(Duration::from_secs(5)).unwrap_or(false)
}

fn say_times(out: &mut impl Write, what: &str, mut times: Vec<f64>) {
    times.sort_by(f64::total_cmp);
    let n = times.len();
    writeln!(out, "{what}: slowest {:.1} ms, middle {:.1} ms, of {n}", times[n - 1], times[n / 2]).unwrap();
}

pub fn inside(args: &[String]) -> u8 {
    let out = std::fs::File::create(&args[0]).expect("somewhere to write");
    let copy = out.try_clone().unwrap();
    std::panic::set_hook(Box::new(move |p| drop(writeln!(&copy, "PANIC {p}"))));
    match args.get(1).map(String::as_str) {
        Some("speed") => speed(out, args.get(2).map(String::as_str) == Some("300")),
        Some("few") => few(out),
        Some("walk") => walk(out),
        _ => 2,
    }
}

struct Deaf;
impl Hears for Deaf {
    fn copied(&self, _: Copied) {}
    fn skipped(&self, _: Why) {}
    fn log(&self, _: &str) {}
}

fn speed(mut out: std::fs::File, small: bool) -> u8 {
    let start = memory();
    let w = if small { World::sample(300) } else { World::many() };
    // It's there for its memory. It's never turned on, so Windows never tells it anything.
    let _listener = Listener::start(Arc::new(Deaf), None);
    let on_disk: u64 = std::fs::read_dir(&w.folder).unwrap().flatten().map(|f| f.metadata().unwrap().len()).sum();
    let items = w.core.keeper.read().unwrap().len();
    writeln!(out, "{items} things, {:.1} MB on the disk", on_disk as f64 / 1048576.0).unwrap();
    sleep(Duration::from_secs(1));

    let (mut opened, mut whole, mut typed) = (vec![], vec![], vec![]);
    let words = ["harbor", "map 12", "firefox", "example.com", "violin", "#0", "kitchen shelf", "number 49", "log", "beside", "finished in", "zqxj", "copper letter", "documents", "picture", "t3 code", "a", "2026-12-26", "the marble", "invoice"];
    let (mut slow, mut most) = ((0.0, String::new()), (0.0f64, 0.0f64));
    for word in words {
        OPENED.store(0, Relaxed);
        let from = Instant::now();
        window::toggle(&w.core, 0);
        if !until(Duration::from_secs(5), || OPENED.load(Relaxed) > 0) {
            writeln!(out, "it never opened; log: {:?}", w.host.0.lock().unwrap()).unwrap();
            return 1;
        }
        whole.push(from.elapsed().as_secs_f64() * 1000.0);
        opened.push(OPENED.load(Relaxed) as f64 / 1000.0);
        if opened.len() == 1 {
            writeln!(out, "{} unlocked on opening", ask(|ui| ui.unlocked()).unwrap()).unwrap();
        }
        sleep(Duration::from_millis(80));
        let mut so_far = String::new();
        for c in word.chars() {
            so_far.push(c);
            TYPED.store(0, Relaxed);
            key(c);
            if !until(Duration::from_secs(5), || TYPED.load(Relaxed) > 0) {
                writeln!(out, "a key was never drawn").unwrap();
                return 1;
            }
            let ms = TYPED.load(Relaxed) as f64 / 1000.0;
            if ms > slow.0 {
                slow = (ms, so_far.clone());
            }
            typed.push(ms);
            sleep(Duration::from_millis(15));
        }
        let m = memory();
        most = (most.0.max(m.0 - start.0), most.1.max(m.1 - start.1));
        // A second press this soon after the first counts as the same one.
        sleep(Duration::from_millis(320));
        window::toggle(&w.core, 0);
        sleep(Duration::from_millis(350));
    }
    say_times(&mut out, "shortcut to drawn, by its own clock", opened);
    say_times(&mut out, "shortcut to drawn, from outside", whole);
    say_times(&mut out, "key to results drawn", typed);
    writeln!(out, "slowest key was the last of \"{}\"", slow.1).unwrap();
    sleep(Duration::from_secs(2));
    let after = memory();
    writeln!(out, "memory before anything: {:.1} MB in use, {:.1} MB in all", start.0, start.1).unwrap();
    writeln!(out, "memory added while open, at most: {:.1} MB in use, {:.1} MB in all", most.0, most.1).unwrap();
    writeln!(out, "memory added after closing 20 times: {:.1} MB in use, {:.1} MB in all", after.0 - start.0, after.1 - start.1).unwrap();
    let (cpu, from) = (processor(), Instant::now());
    sleep(Duration::from_secs(20));
    writeln!(out, "idle: {:.1} ms of processor time in {:.0} s", processor() - cpu, from.elapsed().as_secs_f64()).unwrap();
    window::close_and_wait();
    let log = w.host.0.lock().unwrap().join("\n");
    if !log.is_empty() {
        writeln!(out, "log: {log}").unwrap();
    }
    0
}

/// The memory again with only 8 things, which is nearly all the window toolkit's. The search in Desk Control needs that too.
fn few(mut out: std::fs::File) -> u8 {
    let start = memory();
    let w = World::mockup("on=1\nkeep=7");
    let _listener = Listener::start(Arc::new(Deaf), None);
    for n in 1..=20 {
        window::toggle(&w.core, 0);
        sleep(Duration::from_millis(400));
        window::toggle(&w.core, 0);
        sleep(Duration::from_millis(400));
        if n == 1 || n == 20 {
            sleep(Duration::from_secs(2));
            let m = memory();
            writeln!(out, "8 things, memory added after closing {n} times: {:.1} MB in use, {:.1} MB in all", m.0 - start.0, m.1 - start.1).unwrap();
        }
    }
    window::close_and_wait();
    0
}

/// Start to finish and then wrongly.
fn walk(mut out: std::fs::File) -> u8 {
    let mut bad = 0;
    let mut check = |what: &str, ok: bool| {
        writeln!(out, "{}  {what}", if ok { "ok    " } else { "WRONG " }).unwrap();
        bad += !ok as u8;
    };
    let w = World::mockup("on=1\nkeep=7");
    let pause = |ms| sleep(Duration::from_millis(ms));
    let press = || {
        window::toggle(&w.core, 0);
        pause(400);
    };
    let name = || ask(|ui| ui.current().map(|c| c.name()).unwrap_or_default()).unwrap_or_default();
    let kept = || w.core.keeper.read().unwrap().len();
    let settings = || ask(|ui| ui.win.get_settings()).unwrap_or(false);
    let pasted = || (w.doer.put.lock().unwrap().len(), *w.doer.pasted.lock().unwrap());

    press();
    check("it opens with the newest pinned thing chosen", name() == "cargo build --release");
    check("a screen reader can say the chosen row", {
        let ps = "Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes; $a=[Windows.Automation.AutomationElement]; $c=New-Object Windows.Automation.PropertyCondition($a::NameProperty,'Rocker clipboard'); $w=$a::RootElement.FindFirst('Children',$c); $s=New-Object Windows.Automation.PropertyCondition([Windows.Automation.SelectionItemPattern]::IsSelectedProperty,$true); $r=$w.FindFirst('Descendants',$s); 'chosen: '+$r.Current.Name+' | '+$r.Current.ControlType.ProgrammaticName+' | focus: '+$a::FocusedElement.Current.Name; $w.FindAll('Descendants',[Windows.Automation.Condition]::TrueCondition) | % { $_.Current.ControlType.ProgrammaticName+' | '+$_.Current.Name }";
        let o = std::process::Command::new("powershell").creation_flags(CREATE_NO_WINDOW.0).args(["-NoProfile", "-NonInteractive", "-Command", ps]).output().unwrap();
        let said = String::from_utf8_lossy(&o.stdout).trim().replace("build -?-", "build --") + String::from_utf8_lossy(&o.stderr).trim();
        let _ = std::fs::write(std::env::temp_dir().join("desk-clipboard-reader.txt"), &said);
        said.replace('\u{200C}', "").contains("chosen: cargo build --release, from Terminal") && said.contains("ListItem")
    });
    key(Key::DownArrow);
    pause(50);
    check("the arrow goes down one", name().starts_with("Kitchen shelf"));
    key(Key::PageDown);
    key(Key::PageDown);
    pause(50);
    check("Page Down goes to the end, and stays there", name().starts_with("Thanks, Tuesday"));

    typing("kitchen");
    pause(50);
    check("typing finds it", name().starts_with("Kitchen shelf") && ask(|ui| ui.count()) == Some(1));
    key(Key::Delete);
    pause(50);
    check("Delete doesn't forget while he's typing", kept() == 8);
    key(Key::Return);
    key(Key::Return);
    pause(400);
    check("Enter twice pastes it once, and closes", !is_open() && pasted() == (1, 1));
    check("what's pasted is all of it", w.doer.put.lock().unwrap()[0].text.as_deref() == Some("Kitchen shelf: 82 cm wide, 24 cm deep, 3 brackets"));

    press();
    typing("zz");
    key(Key::Return);
    pause(100);
    check("Enter on nothing does nothing", is_open() && pasted() == (1, 1));
    key(Key::Escape);
    pause(50);
    check("Escape clears what he typed first", is_open() && ask(|ui| ui.typed()).as_deref() == Some(""));
    key(Key::Escape);
    pause(200);
    check("Escape again closes it", !is_open());

    press();
    typing("slint");
    keys(vec![Key::Control.into(), "p".into()]);
    pause(50);
    check("Ctrl+P pins it, and doesn't type a p", ask(|ui| (ui.current().is_some_and(|c| c.state.pinned), ui.typed())) == Some((true, "slint".into())));
    key(Key::Escape);
    pause(50);
    check("and now it's first", name() == "https://slint.dev/docs");
    keys(vec![Key::Control.into(), "p".into()]);
    pause(50);
    check("Ctrl+P again unpins it, and it stays chosen", ask(|ui| ui.current().is_some_and(|c| !c.state.pinned)) == Some(true) && name() == "https://slint.dev/docs");
    key(Key::Delete);
    pause(50);
    check("Delete forgets it", kept() == 7 && !name().contains("slint"));
    typing("tuesday");
    keys(vec![Key::Shift.into(), Key::Delete.into()]);
    pause(50);
    check("Shift+Del forgets while he's typing", kept() == 6);
    key(Key::Escape);
    ask(|ui| (0..9).for_each(|_| if ui.current().is_some_and(|c| c.look() != Look::Picture) { ui.step(1, false) }));
    pause(300);
    check("the picture is shown", ask(|ui| ui.win.get_picture().size().width) == Some(960));
    key(Key::Return);
    pause(900);
    check("a picture is pasted both ways", !is_open() && w.doer.put.lock().unwrap().last().is_some_and(|b| b.png.is_some() && b.dib.is_some()));

    press();
    key(Key::Tab);
    key(Key::Return);
    pause(50);
    check("Tab and Enter open the settings", settings());
    key(Key::RightArrow);
    pause(50);
    check("the right arrow keeps things for 30 days", w.core.keeper.settings().keep == 30);
    key(Key::LeftArrow);
    key(Key::LeftArrow);
    pause(100);
    check("one day clears what's older, and not what's pinned", w.core.keeper.settings().keep == 1 && kept() == 5);
    key(Key::Escape);
    pause(50);
    check("Escape only closes the settings", is_open() && !settings());
    typing("cargo");
    pause(50);
    check("and typing works again", name() == "cargo build --release");
    key(Key::Escape);
    key(Key::Tab);
    key(Key::Return);
    // The three choices of days, Done, Turn off, and then this one.
    (0..6).for_each(|_| key(Key::Tab));
    key(Key::Return);
    pause(50);
    check("clearing asks first", kept() == 5);
    key(Key::Return);
    pause(100);
    check("then it clears all but what's pinned", kept() == 2);
    key(Key::Tab);
    key(Key::Return);
    pause(50);
    check("the pinned count stays until the second press", kept() == 2 && ask(|ui| (ui.win.get_all(), ui.win.get_loose())) == Some((2, 0)));
    key(Key::Return);
    pause(100);
    check("and Clear everything clears those too", kept() == 0);
    key(Key::Escape);
    key(Key::Escape);
    pause(200);
    check("it closes", !is_open());

    w.text("something to paste", "Terminal", 5);
    *w.doer.fails.lock().unwrap() = Some("The window you came from has closed.".into());
    press();
    key(Key::Return);
    pause(200);
    check("what goes wrong is said, and it stays open", ask(|ui| ui.win.get_trouble().contains("has closed")) == Some(true));
    key(Key::Escape);
    pause(50);
    w.core.turn(false);
    key(Key::Delete);
    key(Key::Escape);
    pause(200);
    press();
    key(Key::Return);
    pause(50);
    check("when it's off and empty, Enter turns it on", w.core.keeper.settings().on && is_open());
    window::toggle(&w.core, 0);
    window::toggle(&w.core, 0);
    window::toggle(&w.core, 0);
    pause(400);
    check("pressed three times fast, it closes once", !is_open());
    press();
    window::close_and_wait();
    check("stopping closes it", !is_open());
    // Windows never gives the keyboard to a window on a desktop that isn't the one he's looking at.
    let log: Vec<String> = w.host.0.lock().unwrap().iter().filter(|l| !l.ends_with("Windows said no")).cloned().collect();
    let log = log.join("\n");
    check("nothing else went wrong", log.is_empty());
    if bad > 0 {
        writeln!(out, "{log}").unwrap();
    }
    bad
}
