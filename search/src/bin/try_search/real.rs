//! The real window, on a desktop nobody can see, so nothing shows and nothing takes the keyboard. Nothing is ever
//! opened: a stand-in writes down what would have been.

use std::collections::HashMap;
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use desk_search::act::{Deed, Doer, Real};
use desk_search::apps::{App, Picture};
use desk_search::window::{self, ASKED, MADE, OPENED, SHOWN, TYPED, Ui};
use desk_search::{Config, Search, stage};
use slint::ComponentHandle;
use slint::platform::{Key, WindowEvent};
use windows::Win32::Foundation::*;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::System::Threading::*;
use windows::core::{PCWSTR, PWSTR};

use crate::made::{Desk, World};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Run this program again on a hidden desktop, and print what it says.
pub fn hidden(args: &[String]) -> u8 {
    let name = format!("desk-search-{}", std::process::id());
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
        if WaitForSingleObject(p.hProcess, 240_000) != WAIT_OBJECT_0 {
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

/// Windows' own apps, windows, and pictures, but it only says it opened something.
#[derive(Default)]
struct Quiet(Mutex<Vec<Deed>>);

impl Doer for Quiet {
    fn run(&self, deed: &Deed) -> Result<(), String> {
        self.0.lock().unwrap().push(deed.clone());
        Ok(())
    }
    fn still_open(&self, window: isize) -> bool {
        Real.still_open(window)
    }
    fn apps(&self) -> Result<Vec<App>, String> {
        Real.apps()
    }
    fn open_now(&self, apps: &[App]) -> HashMap<String, isize> {
        Real.open_now(apps)
    }
    fn icon(&self, app: &str, px: u32) -> Option<Picture> {
        Real.icon(app, px)
    }
}

/// MB that only this program has: in memory now, and in all.
fn memory() -> (f64, f64) {
    let mut m = PROCESS_MEMORY_COUNTERS_EX2 { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
    unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut m as *mut _ as *mut _, m.cb).unwrap() };
    (m.PrivateWorkingSetSize as f64 / 1048576.0, m.PrivateUsage as f64 / 1048576.0)
}

/// Milliseconds of processor time so far, and how many times it's been woken isn't known, so only that.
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

fn key(text: impl Into<slint::SharedString>) {
    let text = text.into();
    stage::run(move || {
        // Not from inside `with`, because the key's own callback needs it.
        let mut w = None;
        window::with(|ui| w = Some(ui.win.clone_strong()));
        if let Some(w) = w {
            w.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            w.window().dispatch_event(WindowEvent::KeyReleased { text });
        }
    })
    .unwrap();
}

pub fn until(most: Duration, what: impl Fn() -> bool) -> Option<Duration> {
    let from = Instant::now();
    while !what() {
        if from.elapsed() > most {
            return None;
        }
        std::thread::yield_now();
    }
    Some(from.elapsed())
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
        Some("speed") => speed(out, &args[2..]),
        Some("first") => first(out, &args[2..]),
        Some("walk") => return walk(out),
        Some("mem") => mem(out, &args[2..]),
        Some("idle") => idle(out),
        Some("space") => return crate::space::walk(out, args.get(2).map(String::as_str)),
        _ => return 2,
    }
    0
}

/// With a folder argument, use the real index. By default run entirely on stand-ins.
fn speed(mut out: std::fs::File, args: &[String]) {
    // Without a folder, use only made-up files, apps, and windows.
    let sample = args.is_empty().then(|| {
        let world = World::new();
        for i in 0..1200 {
            world.put(&format!(r"Workshop\drafts\report {i} notes.md"), "");
        }
        world
    });
    let data = sample.as_ref().map_or_else(|| PathBuf::from(&args[0]), |w| w.home.join("data"));
    let host = sample.as_ref().map_or_else(|| Arc::new(Desk::default()), |w| w.host.clone());
    let start = memory();
    let saved = data.join("search-names.bin").exists();
    let from = Instant::now();
    let search = match &sample {
        Some(world) => world.search(),
        None => Search::start_with(Config::standard(&data), host.clone(), Arc::new(Quiet::default())),
    };
    Search::warm_up();
    let shared = &search.core().watch.shared;
    let first = until(Duration::from_secs(60), || shared.names().len() > 1000);
    writeln!(out, "{} list ready after {:.0} ms, with {} names", if saved { "saved" } else { "first" }, first.unwrap_or_default().as_secs_f64() * 1000.0, shared.names().len()).unwrap();
    search.core().watch.settled();
    writeln!(out, "everything read after {:.1} s: {} names, {} folders it may not read", from.elapsed().as_secs_f64(), shared.names().len(), shared.denied()).unwrap();
    sleep(Duration::from_secs(1));
    let idle = memory();
    writeln!(out, "memory added: {:.1} MB in use, {:.1} MB in all (the list itself is {:.1})", idle.0 - start.0, idle.1 - start.1, shared.names().bytes() as f64 / 1048576.0).unwrap();

    let (mut opened, mut whole, mut typed, mut finding) = (vec![], vec![], vec![], vec![]);
    let (mut made, mut shown, mut asked) = (vec![], vec![], vec![]);
    let words = ["firefox", "compare", "readme", "vsc", "bluetooth", "sound", "desk control", "12.5% of 840", "notes", "index", "memory", "evening", "package json", "screenshot", "config", "main", "calculator", "report 2026", "zqxj", "design png"];
    let (mut slow, mut slow_keys): (Vec<(f64, String)>, Vec<(f64, String)>) = Default::default();
    let mut open_memory = (0.0f64, 0.0f64);
    for w in words {
        OPENED.store(0, Relaxed);
        let from = Instant::now();
        search.open();
        if until(Duration::from_secs(5), || OPENED.load(Relaxed) > 0).is_none() {
            writeln!(out, "it never opened, after {} times; is it open: {}", opened.len(), is_open()).unwrap();
            return;
        }
        whole.push(from.elapsed().as_secs_f64() * 1000.0);
        opened.push(OPENED.load(Relaxed) as f64 / 1000.0);
        made.push(MADE.load(Relaxed) as f64 / 1000.0);
        shown.push(SHOWN.load(Relaxed) as f64 / 1000.0);
        asked.push(ASKED.load(Relaxed) as f64 / 1000.0);
        sleep(Duration::from_millis(120));
        let mut so_far = String::new();
        for c in w.chars() {
            so_far.push(c);
            TYPED.store(0, Relaxed);
            key(c);
            if until(Duration::from_secs(5), || TYPED.load(Relaxed) > 0).is_none() {
                writeln!(out, "a key was never drawn").unwrap();
            }
            let ms = TYPED.load(Relaxed) as f64 / 1000.0;
            typed.push(ms);
            slow_keys.push((ms, so_far.clone()));
            let from = Instant::now();
            search.core().find(&so_far);
            finding.push(from.elapsed().as_secs_f64() * 1000.0);
            slow.push((*finding.last().unwrap(), so_far.clone()));
            sleep(Duration::from_millis(30));
        }
        let m = memory();
        open_memory = (open_memory.0.max(m.0 - start.0), open_memory.1.max(m.1 - start.1));
        // Longer than the guard against pressing it twice.
        sleep(Duration::from_millis(350));
        search.open();
        sleep(Duration::from_millis(350));
    }
    writeln!(out, "the first time it opened: {:.1} ms", opened[0]).unwrap();
    say_times(&mut out, "shortcut to drawn, by its own clock", opened);
    say_times(&mut out, "of which: until its contents were made", made);
    say_times(&mut out, "of which: until Windows was asked to show it", shown);
    say_times(&mut out, "of which: until Windows had made it and asked for its first drawing", asked);
    say_times(&mut out, "shortcut to drawn, from outside", whole);
    say_times(&mut out, "key to results drawn", typed);
    say_times(&mut out, "of which finding", finding);
    slow.sort_by(|a, b| b.0.total_cmp(&a.0));
    writeln!(out, "slowest to find: {}", slow.iter().take(8).map(|s| format!("\"{}\" {:.0}", s.1, s.0)).collect::<Vec<_>>().join(", ")).unwrap();
    slow_keys.sort_by(|a, b| b.0.total_cmp(&a.0));
    writeln!(out, "slowest keys: {}", slow_keys.iter().take(5).map(|s| format!("\"{}\" {:.0}", s.1, s.0)).collect::<Vec<_>>().join(", ")).unwrap();
    sleep(Duration::from_secs(2));
    let after = memory();
    writeln!(out, "memory added while open, at most: {:.1} MB in use, {:.1} MB in all", open_memory.0, open_memory.1).unwrap();
    writeln!(out, "memory added after closing 20 times: {:.1} MB in use, {:.1} MB in all", after.0 - start.0, after.1 - start.1).unwrap();
    let (cpu, from) = (processor(), Instant::now());
    sleep(Duration::from_secs(20));
    writeln!(out, "idle: {:.1} ms of processor time in {:.0} s", processor() - cpu, from.elapsed().as_secs_f64()).unwrap();
    search.stop();
    for l in host.log.lock().unwrap().iter() {
        writeln!(out, "log: {}", l.split(r":\").next().unwrap_or_default()).unwrap();
    }
}

/// Private memory by kind: (heaps and other blocks, thread stacks, program files' own data), and the biggest blocks.
fn blocks() -> String {
    use windows::Win32::System::Memory::*;
    let (mut at, mut all) = (0usize, std::collections::BTreeMap::<usize, (usize, bool, bool)>::new());
    let mut m = MEMORY_BASIC_INFORMATION::default();
    while unsafe { VirtualQuery(Some(at as *const _), &mut m, size_of_val(&m)) } != 0 {
        if m.State == MEM_COMMIT && (m.Type == MEM_PRIVATE || (m.Type == MEM_IMAGE && m.Protect.0 & (PAGE_READWRITE.0) != 0)) {
            let e = all.entry(m.AllocationBase as usize).or_default();
            e.0 += m.RegionSize;
            e.1 |= m.Protect.contains(PAGE_GUARD);
            e.2 |= m.Type == MEM_IMAGE;
        }
        at = m.BaseAddress as usize + m.RegionSize;
    }
    let mb = |f: &dyn Fn(&(usize, bool, bool)) -> bool| all.values().filter(|v| f(v)).map(|v| v.0).sum::<usize>() as f64 / 1048576.0;
    let mut big: Vec<f64> = all.values().filter(|v| !v.2).map(|v| v.0 as f64 / 1048576.0).collect();
    big.sort_by(|a, b| b.total_cmp(a));
    format!("blocks {:.1}, stacks {:.1}, programs {:.1}; biggest {}", mb(&|v| !v.1 && !v.2), mb(&|v| v.1), mb(&|v| v.2), big.iter().take(12).map(|b| format!("{b:.1}")).collect::<Vec<_>>().join(" "))
}

/// Where the memory goes, step by step.
fn mem(mut out: std::fs::File, args: &[String]) {
    let start = memory();
    let mut say = |what: &str| {
        let m = memory();
        writeln!(out, "{what:<28} {:5.1} in use {:5.1} in all  {}", m.0 - start.0, m.1 - start.1, blocks()).unwrap();
    };
    say("start");
    desk_search::stage::start().unwrap();
    sleep(Duration::from_millis(300));
    say("the windows' thread");
    let search = Search::start_with(Config::standard(Path::new(&args[0])), Arc::new(Desk::default()), Arc::new(Quiet::default()));
    search.core().watch.settled();
    sleep(Duration::from_secs(1));
    say("the list");
    for round in 0..3 {
        search.open();
        until(Duration::from_secs(5), is_open);
        sleep(Duration::from_millis(400));
        say("open");
        for c in ["f", "i", "r"] {
            key(c);
            sleep(Duration::from_millis(200));
        }
        say("typed fir");
        (0..3).for_each(|_| key('\u{8}'));
        for c in "compare.png".chars() {
            key(c);
            sleep(Duration::from_millis(100));
        }
        sleep(Duration::from_millis(400));
        say("a picture");
        search.open();
        sleep(Duration::from_millis(600));
        say(if round == 0 { "closed" } else { "closed again" });
    }
    sleep(Duration::from_secs(3));
    say("3 s later");
    search.stop();
}

/// The first opening after it starts, which has the most to do.
fn first(mut out: std::fs::File, args: &[String]) {
    let host = Arc::new(Desk::default());
    let search = Search::start_with(Config::standard(Path::new(&args[0])), host, Arc::new(Quiet::default()));
    Search::warm_up();
    search.core().watch.settled();
    sleep(Duration::from_secs(1));
    OPENED.store(0, Relaxed);
    search.open();
    let _ = until(Duration::from_secs(5), || OPENED.load(Relaxed) > 0);
    writeln!(out, "{:.1}", OPENED.load(Relaxed) as f64 / 1000.0).unwrap();
    search.stop();
}

/// What it costs to have it there when nobody's changing any files.
fn idle(mut out: std::fs::File) {
    let world = World::new();
    let search = Search::start_with(world.config(), world.host.clone(), world.doer.clone());
    search.core().watch.settled();
    for _ in 0..2 {
        search.open();
        sleep(Duration::from_millis(500));
    }
    // The real one, except that a hidden desktop never has Explorer in front, so it never listens.
    let space = desk_search::peek::Peek::start(|_| {});
    sleep(Duration::from_secs(3));
    let (cpu, from) = (processor(), Instant::now());
    sleep(Duration::from_secs(30));
    writeln!(out, "idle, with nothing changing: {:.1} ms of processor time in {:.0} s", processor() - cpu, from.elapsed().as_secs_f64()).unwrap();
    space.stop();
    search.stop();
}

/// Start to finish and then wrongly, with made-up files.
fn walk(mut out: std::fs::File) -> u8 {
    let mut bad = 0;
    let mut check = |what: &str, ok: bool| {
        writeln!(out, "{}  {what}", if ok { "ok    " } else { "WRONG " }).unwrap();
        bad += !ok as u8;
    };
    let world = World::new();
    let search = Search::start_with(world.config(), world.host.clone(), world.doer.clone());
    let press = || {
        search.open();
        sleep(Duration::from_millis(400));
    };
    let name = || ask(|ui| ui.current().map(|c| c.name.clone()).unwrap_or_default()).unwrap_or_default();
    // Right away, while everything is still being read.
    search.open();
    "compare".chars().for_each(key);
    sleep(Duration::from_millis(400));
    check("opens and answers while names are still being read", is_open());
    search.core().watch.settled();
    sleep(Duration::from_millis(100));
    check("finds it once they're read, without another key", name().starts_with("compare"));
    check("the pictures and previews arrive", ask(|ui| !ui.win.get_place().is_empty()).unwrap_or(false));
    check("a screen reader can say the chosen row", {
        let ps = "Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes; $a=[Windows.Automation.AutomationElement]; $c=New-Object Windows.Automation.PropertyCondition($a::NameProperty,'Rocker search'); $w=$a::RootElement.FindFirst('Children',$c); $s=New-Object Windows.Automation.PropertyCondition([Windows.Automation.SelectionItemPattern]::IsSelectedProperty,$true); $r=$w.FindFirst('Descendants',$s); 'chosen: '+$r.Current.Name+' | '+$r.Current.ControlType.ProgrammaticName+' | focus: '+$a::FocusedElement.Current.Name";
        let o = std::process::Command::new("powershell").creation_flags(CREATE_NO_WINDOW.0).args(["-NoProfile", "-NonInteractive", "-Command", ps]).output().unwrap();
        let said = String::from_utf8_lossy(&o.stdout).trim().to_owned() + String::from_utf8_lossy(&o.stderr).trim();
        let _ = std::fs::write(std::env::temp_dir().join("desk-search-reader.txt"), &said);
        said.contains("chosen: compare") && said.contains("ListItem")
    });
    press();
    check("the shortcut closes it", !is_open());
    search.open();
    search.open();
    sleep(Duration::from_millis(400));
    check("pressed twice fast, it's open", is_open());
    (0..6).for_each(|_| search.open());
    sleep(Duration::from_millis(400));
    check("pressed six times fast, it still answers", { key('x'); ask(|ui| ui.typed()).is_some() || !is_open() });
    if !is_open() {
        press();
    }
    key(Key::Escape);
    sleep(Duration::from_millis(200));
    check("Escape closes it", !is_open());
    press();
    "boiler".chars().for_each(key);
    key(Key::Return);
    key(Key::Return);
    sleep(Duration::from_millis(400));
    check("Enter twice opens it once, and closes", !is_open() && world.doer.did.lock().unwrap().len() == 1);
    press();
    "lights off".chars().for_each(key);
    key(Key::Return);
    sleep(Duration::from_millis(300));
    check("what goes wrong is said, and it stays open", ask(|ui| ui.win.get_trouble().contains("isn't plugged in")).unwrap_or(false));
    search.stop();
    check("stopping closes it", !is_open());
    let log = world.host.log.lock().unwrap().join("\n");
    // Windows never gives the keyboard to a desktop nobody is looking at, so only that refusal is expected.
    let expected = |l: &str| l.contains("Lights off") || l.ends_with("Windows said no");
    check("nothing else went wrong", !log.lines().any(|l| l.contains("FAILED") && !expected(l)));
    if bad > 0 {
        writeln!(out, "{log}").unwrap();
    }
    bad
}

/// What he'd type and what he'd want, one to a line with a tab between, and where each one comes. A `\\` in what's wanted
/// means a file, and only the end of its path has to match.
pub fn top(data: &Path, list: &Path) {
    let search = Search::start_with(Config::standard(data), Arc::new(Desk::default()), Arc::new(Quiet::default()));
    search.core().watch.settled();
    search.core().refresh_now();
    let (mut first, mut all) = (0, 0);
    for (typed, wanted) in std::fs::read_to_string(list).unwrap().lines().filter_map(|l| l.split_once('\t')) {
        let from = Instant::now();
        let r = search.core().find(typed);
        let ms = from.elapsed().as_secs_f64() * 1000.0;
        let is = |f: &desk_search::find::Found| if wanted.contains('\\') { f.path().is_some_and(|p| p.to_string_lossy().ends_with(wanted)) } else { f.name == wanted };
        let at = r.rows.iter().position(is);
        all += 1;
        first += (at == Some(0)) as usize;
        println!("{typed:<22} {:>4}  {ms:.0} ms{}", at.map_or("none".into(), |a| (a + 1).to_string()), if at == Some(0) { String::new() } else { format!("  (first is {:?})", r.rows.first().map(|f| (f.kind, f.path().is_none().then(|| f.name.clone()), &f.near))) });
    }
    println!("{first} of {all} on top");
}

/// For each path in a list made by another program: is it on ours, and does typing its name find it?
pub fn found(data: &Path, list: &Path) {
    let search = Search::start_with(Config::standard(data), Arc::new(Desk::default()), Arc::new(Quiet::default()));
    search.core().watch.settled();
    let text = std::fs::read_to_string(list).unwrap();
    // Many files share a name and even a folder's name, such as an old copy of a whole project, so he'd type more.
    let mut by: Vec<(String, [usize; 3], [usize; 5])> = Vec::new();
    let mut slowest = [0.0f64; 3];
    let mut again: Vec<(f64, f64)> = Vec::new();
    for (tag, path) in text.lines().filter_map(|l| l.split_once('\t')) {
        if by.last().is_none_or(|b| b.0 != tag) {
            by.push((tag.into(), [0; 3], [0; 5]));
        }
        let (_, n, pages) = by.last_mut().unwrap();
        let path = Path::new(path);
        n[0] += 1;
        n[1] += path.symlink_metadata().is_err() as usize;
        n[2] += search.core().watch.shared.names().find(path).is_some() as usize;
        let mut typed = String::new();
        let parts = path.ancestors().filter_map(Path::file_name).take(pages.len());
        for (i, part) in parts.enumerate() {
            typed = format!("{typed} {}", part.to_string_lossy());
            let from = Instant::now();
            let rows = search.core().find(&typed).rows;
            let long = &mut slowest[match typed.split_whitespace().count() { 0..=3 => 0, 4..=6 => 1, _ => 2 }];
            let ms = from.elapsed().as_secs_f64() * 1000.0;
            *long = long.max(ms);
            if ms > 50.0 {
                // Slow every time, or was the PC busy just then?
                let from = Instant::now();
                search.core().find(&typed);
                again.push((ms, from.elapsed().as_secs_f64() * 1000.0));
            }
            if rows.iter().take(9).any(|r| r.path() == Some(path)) {
                pages[i..].iter_mut().for_each(|p| *p += 1);
                break;
            }
        }
    }
    for (tag, n, p) in by {
        println!("{tag}: {} picked, {} gone since, {} on the list; on the first page by its name {}, and 1 to 4 of its folders {:?}", n[0], n[1], n[2], p[0], &p[1..]);
    }
    println!("slowest answer to 1 to 3 words, 4 to 6, and more: {slowest:.0?} ms; over 50 ms, and the same one asked again: {again:.0?}");
}
