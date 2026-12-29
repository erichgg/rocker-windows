//! Runs it alone, on his real microphones, and only reads: nothing in here can mute, unmute, or open one.
//!
//! try-mic now             who has a microphone open now, each microphone, and how long a full look takes
//! try-mic watch SECONDS   says each change as it comes
//! try-mic cost SECONDS    memory, processor time, and wake-ups while it waits
//! try-mic check           the self-check
//! try-mic raw             every session as Windows gives it
//!
//! On made-up microphones:
//!
//! try-mic shots FOLDER    every state of the panel, the row, and the icon, as pictures
//! try-mic walk            the real icon thread and panel, on a desktop nobody can see

mod shots;
mod walk;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::thread::sleep;
use std::time::{Duration, Instant};

use desk_mic::{Mics, Now};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::Win32::System::WindowsProgramming::QueryProcessCycleTime;

fn show(now: &Now) {
    for m in &now.mics {
        println!("  mic   {}, {} ({:?})  muted {:?}  mutes itself {:?}  undone {}", m.name, m.by, m.link, m.muted, m.mutes_itself, m.undone.is_some());
    }
    for a in &now.apps {
        println!("  app   {}  {:?}  hears {:?}  shared {}", a.name, a.state, now.hears(a), a.shared);
    }
    println!("  all muted {}  unread {}  wrong {:?}", now.all_muted(), now.unread, now.wrong);
}

fn memory() -> f64 {
    let mut m = PROCESS_MEMORY_COUNTERS_EX::default();
    let _ = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut m as *mut _ as *mut PROCESS_MEMORY_COUNTERS, size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32) };
    m.PrivateUsage as f64 / 1048576.0
}

/// Milliseconds of processor time, and processor cycles, which count even the shortest work.
fn work() -> (f64, u64) {
    let [mut made, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
    let mut cycles = 0;
    unsafe {
        let _ = GetProcessTimes(GetCurrentProcess(), &mut made, &mut ended, &mut kernel, &mut user);
        let _ = QueryProcessCycleTime(GetCurrentProcess(), &mut cycles);
    }
    let number = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
    ((number(kernel) + number(user)) as f64 / 10_000.0, cycles)
}

fn main() {
    rocker_theme::Chosen::set_for_try();
    let words: Vec<String> = std::env::args().skip(1).collect();
    let seconds = Duration::from_secs(words.get(1).and_then(|s| s.parse().ok()).unwrap_or(10));
    // Its own record, away from the app's.
    let record = std::env::temp_dir().join("try-mic-apps.txt");
    let log: desk_mic::Log = Arc::new(|line: &str| println!("  log   {line}"));
    match words.first().map(String::as_str) {
        Some("now") => {
            let (tell, heard) = channel();
            let began = Instant::now();
            let mics = Mics::start(log, record, false, move |now| drop(tell.send((Instant::now(), now))));
            let (at, now) = heard.recv().expect("it always says what there is");
            show(&now);
            println!("  first look took {:.1} ms", (at - began).as_secs_f64() * 1000.0);
            let before = work();
            for _ in 0..20 {
                mics.look();
                sleep(Duration::from_millis(50));
            }
            println!("  each look after that takes {:.2} ms of processor time", (work().0 - before.0) / 20.0);
        }
        Some("watch") => {
            let began = Instant::now();
            let _mics = Mics::start(log, record, false, move |now| {
                println!("{:.1} s", began.elapsed().as_secs_f64());
                show(&now);
            });
            sleep(seconds);
        }
        Some("cost") => {
            let empty = memory();
            let changes = Arc::new(AtomicUsize::new(0));
            let count = changes.clone();
            let _mics = Mics::start(log, record, false, move |_| {
                count.fetch_add(1, Ordering::Relaxed);
            });
            sleep(Duration::from_secs(3));
            let (before, from) = (work(), changes.load(Ordering::Relaxed));
            sleep(seconds);
            let after = work();
            println!("  memory {:.2} MB, of which it adds {:.2} MB", memory(), memory() - empty);
            println!("  in {} s: {:.1} ms of processor time, {} thousand cycles, {} changes", seconds.as_secs(), after.0 - before.0, (after.1 - before.1) / 1000, changes.load(Ordering::Relaxed) - from);
        }
        Some("check") => desk_mic::check().iter().for_each(|(what, how)| println!("  {what}: {how:?}")),
        Some("discord") => println!("  muted in Discord: {:?}", desk_mic::discord::read_once()),
        Some("raw") => desk_mic::raw().iter().for_each(|line| println!("  {line}")),
        Some("shots") => shots::all(words.get(1).expect("a folder").as_ref()),
        Some("walk") => std::process::exit(walk::hidden() as i32),
        Some("inside") => std::process::exit(walk::inside(words[1].clone().into()) as i32),
        _ => println!("try-mic now | watch SECONDS | cost SECONDS | check | discord | raw | shots FOLDER | walk"),
    }
}
