//! `dock-bench`: what a program costs while it sits there, measured from outside on a desktop nobody can see.
//!
//! It starts the program, times its first picture, lets it rest, and then watches it for a while: memory, processor
//! time, how often Windows woke it, threads, and the size of its file. It can also read the program's windows the way
//! a screen reader would, and say what that cost. It works on any program, so the same numbers can be taken for two.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2};
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::System::Threading::*;
use windows::Win32::System::WindowsProgramming::QueryProcessCycleTime;
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, TreeScope_Children};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR, PWSTR};

const HELP: &str = "\
dock-bench: what a program costs at rest, on a hidden desktop.

  dock-bench --exe PROGRAM [--arg A]... [options]

Options:
  --arg A          one argument for the program. Repeat it for more
  --rest SECONDS   how long to let it settle before the first reading. 60 unless set
  --watch SECONDS  how long to watch it after that. 60 unless set
  --names          afterwards, read its windows as a screen reader would, and measure again
  --event NAME     the name of the event the program sets when its first picture is up. Passed to it as
                   ROCKER_DOCK_FRAME_EVENT. One is made up unless set
  --hit X,Y        say whose window a press at that point would land on. May be given more than once
  --max-wakes N    fail if Windows woke it more than N times while watched
  --max-mb N       fail if its private memory at rest is over N MB
  --json           print the figures as one JSON object
  --also LINE      after the first frame (measure unless --look is given), start this command line beside it on the
                   hidden desktop, and look at the program at each --look time. For a script of made-up windows
  --look MS        with --also: this long after starting it, list the program's windows and what a screen reader
                   hears in them. May be given more than once
  --wait SECONDS   don't measure: run it on the hidden desktop, wait this long for it to end, and pass on its
                   exit code. For a program that writes its pictures and ends
  --help           this text

What it prints:
  first frame      milliseconds from starting the program to the event being set
  private bytes    memory only this program has, in MB (what it has asked Windows for)
  private in RAM   the part of that in memory now, in MB (Task Manager's \"Memory\" column)
  processor        milliseconds of processor time while watched
  wake-ups         how many times Windows switched one of its threads in while watched
  threads, handles, size of the program file

Exit codes: 0 fine, 1 the program didn't start or ended early, 2 the command line wasn't understood,
3 it ran but went over --max-wakes or --max-mb.
";

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: u32, to: *mut c_void, size: u32, needed: *mut u32) -> i32;
}

fn wide(text: &str) -> Vec<u16> {
    std::ffi::OsStr::new(text).encode_wide().chain([0]).collect()
}

/// One reading of a process.
#[derive(Clone, Default, Debug)]
struct Reading {
    private_bytes: u64,
    private_in_ram: u64,
    processor_ms: f64,
    cycles: u64,
    /// Each thread's number, and how many times Windows has switched it in since it began.
    switches: Vec<(u64, u64)>,
    threads: u32,
    handles: u32,
    gdi: u32,
    user: u32,
}

/// Each thread and how many times it's been switched in, from the list Task Manager itself reads.
fn threads_of(pid: u32) -> Option<Vec<(u64, u64)>> {
    let mut size = 1u32 << 20;
    loop {
        let mut buffer = vec![0u64; size as usize / 8 + 1];
        let mut needed = 0u32;
        // Safety: Windows fills at most `size` bytes of a buffer that long, aligned for the pointers in it.
        let status = unsafe { NtQuerySystemInformation(5, buffer.as_mut_ptr() as *mut c_void, size, &mut needed) };
        if status == 0xC000_0004u32 as i32 {
            size = needed + (1 << 16);
            continue;
        }
        if status != 0 {
            return None;
        }
        let bytes = buffer.as_ptr() as *const u8;
        let mut at = 0usize;
        // Safety: each entry says where the next one starts, and the list ends with a zero. The offsets are those of
        // SYSTEM_PROCESS_INFORMATION and SYSTEM_THREAD_INFORMATION on 64-bit Windows.
        unsafe {
            loop {
                let next = *(bytes.add(at) as *const u32) as usize;
                let count = *(bytes.add(at + 4) as *const u32);
                let id = *(bytes.add(at + 80) as *const u64);
                if id == pid as u64 {
                    let thread = |t: usize| (*(bytes.add(at + 256 + t * 80 + 48) as *const u64), *(bytes.add(at + 256 + t * 80 + 64) as *const u32) as u64);
                    return Some((0..count as usize).map(thread).collect());
                }
                if next == 0 {
                    return None;
                }
                at += next;
            }
        }
    }
}

fn read(process: HANDLE, pid: u32) -> Option<Reading> {
    let mut r = Reading::default();
    // Safety: each call fills a struct or number of the size it's told, about a process we hold open.
    unsafe {
        let mut m = PROCESS_MEMORY_COUNTERS_EX2 { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
        GetProcessMemoryInfo(process, &mut m as *mut _ as *mut PROCESS_MEMORY_COUNTERS, m.cb).ok()?;
        (r.private_bytes, r.private_in_ram) = (m.PrivateUsage as u64, m.PrivateWorkingSetSize as u64);
        let (mut made, mut ended, mut kernel, mut user) = Default::default();
        GetProcessTimes(process, &mut made, &mut ended, &mut kernel, &mut user).ok()?;
        let ms = |t: FILETIME| ((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64) as f64 / 10_000.0;
        r.processor_ms = ms(kernel) + ms(user);
        let _ = QueryProcessCycleTime(process, &mut r.cycles);
        let _ = GetProcessHandleCount(process, &mut r.handles);
        (r.gdi, r.user) = (GetGuiResources(process, GR_GDIOBJECTS), GetGuiResources(process, GR_USEROBJECTS));
    }
    r.switches = threads_of(pid)?;
    r.threads = r.switches.len() as u32;
    Some(r)
}

/// Every window of this process that's showing on this thread's desktop, with its title.
fn windows_of(pid: u32) -> Vec<(HWND, String)> {
    unsafe extern "system" fn each(window: HWND, to: LPARAM) -> BOOL {
        // Safety: `to` is the list this function was handed below, which outlives the call.
        unsafe { (*(to.0 as *mut Vec<HWND>)).push(window) };
        true.into()
    }
    let mut all: Vec<HWND> = Vec::new();
    // Safety: lists the windows of the desktop this thread is on into a list that lives until it returns.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut all as *mut _ as isize));
    }
    all.into_iter()
        .filter_map(|w| {
            let mut owner = 0;
            let mut title = [0u16; 128];
            // Safety: plain questions about a window, into buffers of the sizes given.
            unsafe {
                GetWindowThreadProcessId(w, Some(&mut owner));
                if owner != pid || !IsWindowVisible(w).as_bool() {
                    return None;
                }
                let n = GetWindowTextW(w, &mut title);
                Some((w, String::from_utf16_lossy(&title[..n as usize])))
            }
        })
        .collect()
}

/// Whose window a press at this point of the hidden desktop would land on.
fn window_at(x: i32, y: i32, pid: u32) -> String {
    // Safety: plain questions about the desktop this thread is on.
    unsafe {
        let window = WindowFromPoint(POINT { x, y });
        if window.is_invalid() {
            return "nothing".into();
        }
        let (mut owner, mut title) = (0, [0u16; 128]);
        GetWindowThreadProcessId(window, Some(&mut owner));
        let n = GetWindowTextW(window, &mut title);
        let title = String::from_utf16_lossy(&title[..n as usize]);
        if owner == pid { title } else { format!("another program's window \"{title}\"") }
    }
}

/// What a screen reader would hear: each window's name, and the name of everything in it.
fn names(pid: u32) -> Result<Vec<(String, Vec<String>)>, String> {
    // Safety: ordinary COM calls on this thread, each checked.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let reader: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).map_err(|e| e.message())?;
        let everything = reader.CreateTrueCondition().map_err(|e| e.message())?;
        let mut out = Vec::new();
        for (window, title) in windows_of(pid) {
            let Ok(element) = reader.ElementFromHandle(window) else { continue };
            let name = element.CurrentName().map(|n| n.to_string()).unwrap_or(title);
            let mut inside = Vec::new();
            if let Ok(found) = element.FindAll(TreeScope_Children, &everything) {
                for i in 0..found.Length().unwrap_or(0) {
                    if let Ok(child) = found.GetElement(i) {
                        inside.push(child.CurrentName().map(|n| n.to_string()).unwrap_or_default());
                    }
                }
            }
            out.push((name, inside));
        }
        Ok(out)
    }
}

struct Asked {
    exe: String,
    args: Vec<String>,
    rest: u64,
    watch: u64,
    names: bool,
    event: Option<String>,
    max_wakes: Option<u64>,
    max_mb: Option<f64>,
    json: bool,
    wait: Option<u64>,
    /// Points on the screen to ask "whose window takes a press here?" about.
    hits: Vec<(i32, i32)>,
    also: Option<String>,
    looks: Vec<u64>,
}

fn parse(args: &[String]) -> Result<Asked, String> {
    let mut a = Asked { exe: String::new(), args: Vec::new(), rest: 60, watch: 60, names: false, event: None, max_wakes: None, max_mb: None, json: false, wait: None, hits: Vec::new(), also: None, looks: Vec::new() };
    let mut all = args.iter();
    while let Some(arg) = all.next() {
        let mut value = || all.next().cloned().ok_or(format!("{arg} needs a value. Run dock-bench --help"));
        let number = |v: String| v.parse::<f64>().map_err(|_| format!("{v} isn't a number"));
        match arg.as_str() {
            "--exe" => a.exe = value()?,
            "--arg" => a.args.push(value()?),
            "--rest" => a.rest = number(value()?)? as u64,
            "--watch" => a.watch = number(value()?)? as u64,
            "--names" => a.names = true,
            "--event" => a.event = Some(value()?),
            "--max-wakes" => a.max_wakes = Some(number(value()?)? as u64),
            "--max-mb" => a.max_mb = Some(number(value()?)?),
            "--json" => a.json = true,
            "--hit" => {
                let v = value()?;
                let point = v.split_once(',').and_then(|(x, y)| Some((x.trim().parse().ok()?, y.trim().parse().ok()?)));
                a.hits.push(point.ok_or(format!("--hit wants X,Y and got {v}"))?);
            }
            "--wait" => a.wait = Some(number(value()?)? as u64),
            "--also" => a.also = Some(value()?),
            "--look" => a.looks.push(number(value()?)? as u64),
            other => return Err(format!("{other} isn't something dock-bench knows. Run dock-bench --help")),
        }
    }
    if a.exe.is_empty() {
        return Err("it needs --exe PROGRAM. Run dock-bench --help".into());
    }
    Ok(a)
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{HELP}");
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("dock-bench {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let asked = match parse(&args) {
        Ok(a) => a,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::from(2);
        }
    };
    let Ok(exe) = std::fs::canonicalize(&asked.exe) else {
        eprintln!("there's no program at {}", asked.exe);
        return ExitCode::from(1);
    };
    let size = std::fs::metadata(&exe).map(|m| m.len()).unwrap_or(0);
    let exe = exe.to_string_lossy().trim_start_matches(r"\\?\").to_owned();
    let mut line = format!("\"{exe}\"");
    asked.args.iter().for_each(|a| line += &format!(" \"{a}\""));
    let own = std::process::id();
    let desktop_name = format!("rocker-dock-bench-{own}");
    let event_name = asked.event.clone().unwrap_or(format!("rocker-dock-frame-{own}"));

    let (process, pid, first_frame) = {
        let (mut line, mut desktop, event_wide) = (wide(&line), wide(&desktop_name), wide(&event_name));
        // Safety: a desktop of our own that nobody sees, an event of our own, and one child started on that desktop.
        // This thread has no windows, so it may move to the new desktop, where it can find the child's.
        unsafe {
            let Ok(desk) = CreateDesktopW(PCWSTR(desktop.as_ptr()), None, None, DESKTOP_CONTROL_FLAGS(0), GENERIC_ALL.0, None) else {
                eprintln!("Windows wouldn't make a hidden desktop");
                return ExitCode::from(1);
            };
            let _ = SetThreadDesktop(desk);
            let event = CreateEventW(None, true, false, PCWSTR(event_wide.as_ptr())).unwrap_or_default();
            std::env::set_var("ROCKER_DOCK_FRAME_EVENT", &event_name);
            let start = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, lpDesktop: PWSTR(desktop.as_mut_ptr()), ..Default::default() };
            let mut p = PROCESS_INFORMATION::default();
            let from = Instant::now();
            if CreateProcessW(None, Some(PWSTR(line.as_mut_ptr())), None, None, false, CREATE_NO_WINDOW, None, None, &start, &mut p).is_err() {
                eprintln!("{exe} didn't start");
                return ExitCode::from(1);
            }
            let first = (WaitForSingleObject(event, 20_000) == WAIT_OBJECT_0).then(|| from.elapsed().as_secs_f64() * 1000.0);
            let _ = CloseHandle(p.hThread);
            (p.hProcess, p.dwProcessId, first)
        }
    };
    let still_running = || unsafe { WaitForSingleObject(process, 0) } == WAIT_TIMEOUT;
    let stop = || unsafe {
        // Safety: the process is the one this program started.
        let _ = TerminateProcess(process, 1);
        WaitForSingleObject(process, 5000);
    };

    if let Some(seconds) = asked.wait {
        // Safety: waits on the process this program started, and reads how it ended.
        unsafe {
            if WaitForSingleObject(process, seconds as u32 * 1000) != WAIT_OBJECT_0 {
                eprintln!("{exe} was still running after {seconds} s, so it was stopped");
                stop();
                return ExitCode::from(1);
            }
            let mut code = 1u32;
            let _ = GetExitCodeProcess(process, &mut code);
            return ExitCode::from(code as u8);
        }
    }
    let mut companion = None;
    if let Some(also) = &asked.also {
        let (mut line, mut desktop) = (wide(also), wide(&desktop_name));
        let start = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, lpDesktop: PWSTR(desktop.as_mut_ptr()), ..Default::default() };
        let mut other = PROCESS_INFORMATION::default();
        // Safety: a second child of ours on the same hidden desktop, stopped again below.
        if unsafe { CreateProcessW(None, Some(PWSTR(line.as_mut_ptr())), None, None, false, CREATE_NO_WINDOW, None, None, &start, &mut other) }.is_err() {
            eprintln!("{also} didn't start");
            stop();
            return ExitCode::from(1);
        }
        if asked.looks.is_empty() {
            companion = Some(other);
        } else {
            let from = Instant::now();
            let mut looks = asked.looks.clone();
            looks.sort();
            let mut out = Vec::new();
            for at in looks {
                std::thread::sleep(Duration::from_millis(at).saturating_sub(from.elapsed()));
                let windows: Vec<String> = windows_of(pid).into_iter().map(|(_, t)| t).collect();
                let others: Vec<String> = windows_of(other.dwProcessId).into_iter().map(|(_, t)| t).collect();
                let cells: Vec<String> = names(pid).unwrap_or_default().into_iter().flat_map(|(_, inside)| inside).collect();
                if asked.json {
                    let list = |all: &[String]| all.iter().map(|w| quoted(w)).collect::<Vec<_>>().join(",");
                    out.push(format!("{{\"at_ms\":{at},\"windows\":[{}],\"cells\":[{}],\"beside\":[{}]}}", list(&windows), list(&cells), list(&others)));
                } else {
                    println!("at {at} ms: windows {}", if windows.is_empty() { "none".into() } else { windows.join(" | ") });
                    println!("  cells: {}", if cells.is_empty() { "none".into() } else { cells.join(" | ") });
                    println!("  the other program's windows: {}", if others.is_empty() { "none".into() } else { others.join(" | ") });
                }
            }
            let alive = still_running();
            // Safety: both are processes this program started.
            unsafe {
                let _ = TerminateProcess(other.hProcess, 1);
                let _ = CloseHandle(other.hThread);
            }
            stop();
            if asked.json {
                println!("{{\"program\":{},\"first_frame_ms\":{},\"still_running\":{alive},\"looks\":[{}]}}", quoted(&exe), first_frame.map_or("null".into(), |f| format!("{f:.1}")), out.join(","));
            } else if !alive {
                println!("FAIL the program ended by itself");
            }
            return if alive { ExitCode::SUCCESS } else { ExitCode::from(1) };
        }
    }
    struct Companion(Option<PROCESS_INFORMATION>);
    impl Drop for Companion {
        fn drop(&mut self) {
            if let Some(p) = &self.0 {
                unsafe { let _ = TerminateProcess(p.hProcess, 0); let _ = CloseHandle(p.hProcess); let _ = CloseHandle(p.hThread); }
            }
        }
    }
    let _companion = Companion(companion);
    std::thread::sleep(Duration::from_secs(asked.rest));
    let (Some(rest), true) = (read(process, pid), still_running()) else {
        eprintln!("{exe} ended before it could be measured");
        stop();
        return ExitCode::from(1);
    };
    let shown = windows_of(pid);
    let hits: Vec<((i32, i32), String)> = asked.hits.iter().map(|&(x, y)| ((x, y), window_at(x, y, pid))).collect();
    let from = Instant::now();
    std::thread::sleep(Duration::from_secs(asked.watch));
    let watched = from.elapsed().as_secs_f64();
    let Some(after) = read(process, pid) else {
        eprintln!("{exe} ended while it was being watched");
        stop();
        return ExitCode::from(1);
    };
    let read_names = asked.names.then(|| names(pid));
    let after_names = asked.names.then(|| {
        std::thread::sleep(Duration::from_secs(5));
        read(process, pid)
    });
    stop();

    let mb = |b: u64| b as f64 / 1_048_576.0;
    // Thread by thread, because a thread that ends takes its count with it. One that began while watched counts in full.
    let before = |thread: u64| rest.switches.iter().find(|(t, _)| *t == thread).map_or(0, |(_, n)| *n);
    let wakes: u64 = after.switches.iter().map(|(t, n)| n.saturating_sub(before(*t))).sum();
    let ended = rest.switches.iter().filter(|(t, _)| !after.switches.iter().any(|(a, _)| a == t)).count();
    let (processor, cycles) = (after.processor_ms - rest.processor_ms, after.cycles - rest.cycles);
    let over_wakes = asked.max_wakes.is_some_and(|most| wakes > most);
    let over_mb = asked.max_mb.is_some_and(|most| mb(rest.private_bytes) > most);

    if asked.json {
        let mut out = format!(
            "{{\"program\":{},\"size_bytes\":{size},\"first_frame_ms\":{},\"rest_seconds\":{},\"watch_seconds\":{watched:.1},\"private_bytes_mb\":{:.2},\"private_in_ram_mb\":{:.2},\"processor_ms\":{processor:.1},\"processor_cycles\":{cycles},\"wake_ups\":{wakes},\"threads_ended_while_watched\":{ended},\"threads\":{},\"handles\":{},\"gdi_objects\":{},\"user_objects\":{},\"windows\":[{}]",
            quoted(&exe),
            first_frame.map_or("null".into(), |f| format!("{f:.1}")),
            asked.rest,
            mb(rest.private_bytes),
            mb(rest.private_in_ram),
            after.threads,
            after.handles,
            after.gdi,
            after.user,
            shown.iter().map(|(_, t)| quoted(t)).collect::<Vec<_>>().join(","),
        );
        if !hits.is_empty() {
            out += &format!(",\"hits\":[{}]", hits.iter().map(|((x, y), w)| format!("{{\"at\":[{x},{y}],\"window\":{}}}", quoted(w))).collect::<Vec<_>>().join(","));
        }
        if let Some(read_names) = &read_names {
            let all = read_names.as_ref().map(|n| n.iter().map(|(w, inside)| format!("{{\"window\":{},\"cells\":[{}]}}", quoted(w), inside.iter().map(|c| quoted(c)).collect::<Vec<_>>().join(","))).collect::<Vec<_>>().join(","));
            out += &format!(",\"names\":[{}]", all.unwrap_or_default());
        }
        if let Some(Some(n)) = after_names {
            out += &format!(",\"after_names_private_bytes_mb\":{:.2},\"after_names_private_in_ram_mb\":{:.2},\"after_names_threads\":{}", mb(n.private_bytes), mb(n.private_in_ram), n.threads);
        }
        println!("{out},\"over_max_wakes\":{over_wakes},\"over_max_mb\":{over_mb}}}");
    } else {
        println!("program          {exe}");
        println!("size             {:.2} MB ({size} bytes)", mb(size));
        println!("first frame      {}", first_frame.map_or("it never said".into(), |f| format!("{f:.1} ms from starting it")));
        println!("after {} s of rest:", asked.rest);
        println!("  private bytes  {:.2} MB", mb(rest.private_bytes));
        println!("  private in RAM {:.2} MB", mb(rest.private_in_ram));
        println!("watched for {watched:.1} s:");
        println!("  processor      {processor:.1} ms ({cycles} cycles)");
        println!("  wake-ups       {wakes}");
        if ended > 0 {
            println!("                 {ended} thread(s) ended while watched, and what they did last isn't counted");
        }
        println!("  threads        {}", after.threads);
        println!("  handles        {}, with {} drawing objects and {} window objects", after.handles, after.gdi, after.user);
        println!("  windows shown  {}", shown.iter().map(|(_, t)| format!("\"{t}\"")).collect::<Vec<_>>().join(", "));
        for ((x, y), window) in &hits {
            println!("  a press at {x},{y} lands on {window}");
        }
        match &read_names {
            Some(Ok(all)) => {
                for (window, inside) in all {
                    println!("  a screen reader hears \"{window}\": {}", if inside.is_empty() { "nothing inside".into() } else { inside.join(" | ") });
                }
            }
            Some(Err(why)) => println!("  a screen reader couldn't be started: {why}"),
            None => {}
        }
        if let Some(Some(n)) = after_names {
            println!("after a screen reader has read it:");
            println!("  private bytes  {:.2} MB", mb(n.private_bytes));
            println!("  private in RAM {:.2} MB", mb(n.private_in_ram));
            println!("  threads        {}", n.threads);
        }
        if over_wakes {
            println!("FAIL it was woken {wakes} times, over the {} allowed", asked.max_wakes.unwrap_or(0));
        }
        if over_mb {
            println!("FAIL its private memory is over the {} MB allowed", asked.max_mb.unwrap_or(0.0));
        }
    }
    if over_wakes || over_mb { ExitCode::from(3) } else { ExitCode::SUCCESS }
}
