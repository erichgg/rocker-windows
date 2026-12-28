//! The real icon thread and the real panel window, on made-up microphones and on a desktop nobody can see. Nothing shows,
//! nothing takes the keyboard, and nothing in here can reach a real microphone.

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use desk_mic::made::{Made, World, using};
use desk_mic::screens::{Ask, Row, Screens, ask, panel};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition};
use windows::Win32::Foundation::*;
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, PWSTR, w};

use crate::{memory, work};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Run this program again on a hidden desktop, and print what it says. After ../search's try_search.
pub fn hidden() -> u8 {
    let name = format!("desk-mic-{}", std::process::id());
    let said = std::env::temp_dir().join(format!("{name}.txt"));
    let line = format!("\"{}\" inside \"{}\"", std::env::current_exe().unwrap().display(), said.display());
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

struct Walk {
    out: std::fs::File,
    wrong: usize,
}

impl Walk {
    fn say(&mut self, what: &str, ok: bool) {
        self.wrong += usize::from(!ok);
        writeln!(self.out, "  {} {what}", if ok { "ok    " } else { "WRONG " }).unwrap();
    }

    fn comes(&mut self, what: &str, is: impl Fn() -> bool) {
        let from = Instant::now();
        while !is() && from.elapsed() < Duration::from_secs(5) {
            sleep(Duration::from_millis(2));
        }
        let ok = is();
        self.say(&format!("{what} ({} ms)", from.elapsed().as_millis()), ok);
    }
}

/// Where the panel's window really is.
fn rect() -> Option<[i32; 4]> {
    let w = unsafe { FindWindowW(None, w!("Rocker microphone")) }.ok()?;
    let mut r = RECT::default();
    unsafe { GetClientRect(w, &mut r) }.ok()?;
    let mut at = POINT::default();
    let _ = unsafe { windows::Win32::Graphics::Gdi::ClientToScreen(w, &mut at) };
    Some([at.x, at.y, at.x + r.right, at.y + r.bottom])
}

fn asks<T: Send + 'static>(job: impl FnOnce(&panel::PanelWindow) -> T + Send + 'static) -> Option<T> {
    panel::with(job)
}

fn head() -> String {
    asks(|w| w.global::<panel::Mic>().get_head().to_string()).unwrap_or_default()
}

/// Click here, in the mockup's own pixels, through the same way in as a real click.
fn click(x: f32, y: f32) {
    asks(move |w| {
        let (position, button) = (LogicalPosition::new(x, y), PointerEventButton::Left);
        w.window().dispatch_event(WindowEvent::PointerMoved { position });
        w.window().dispatch_event(WindowEvent::PointerPressed { position, button });
        w.window().dispatch_event(WindowEvent::PointerReleased { position, button });
    });
}

fn key(key: Key) {
    asks(move |w| {
        w.window().dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        w.window().dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    });
}

pub fn inside(out: PathBuf) -> u8 {
    let out = std::fs::File::create(out).expect("somewhere to write");
    let copy = out.try_clone().unwrap();
    std::panic::set_hook(Box::new(move |p| drop(writeln!(&copy, "PANIC {p}"))));
    let mut t = Walk { out, wrong: 0 };
    let home = std::env::temp_dir().join(format!("desk-mic-walk-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let logged = Arc::new(Mutex::new(vec![]));
    let l = logged.clone();
    let log: desk_mic::Log = Arc::new(move |line: &str| l.lock().unwrap().push(line.to_string()));

    let empty = memory();
    let made = Made::new(World::usual());
    let screens = Screens::start_made(made.clone(), log.clone(), &home, None);
    let said = |start: &str| made.get().said.last().is_some_and(|s| s.starts_with(start));
    t.comes("the icon is red, because Discord is listening", || said("Live 1 app is listening\nDiscord"));
    let rest = memory();
    let before = work();
    sleep(Duration::from_secs(5));
    let after = work();
    writeln!(t.out, "         at rest it adds {:.2} MB, and used {:.1} ms and {} thousand cycles in 5 s", rest - empty, after.0 - before.0, (after.1 - before.1) / 1000).unwrap();

    ask(Ask::Open);
    t.comes("another program can open the panel", || head() == "1 app is listening");
    t.comes("its window is there", || rect().is_some());
    sleep(Duration::from_millis(300));
    let first = rect().unwrap_or_default();
    let at = || unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    t.say(&format!("it's in the corner, where the icon would be: {first:?} on {:?}", at()), first[2] > at().0 - 40 && first[3] > at().1 - 90);
    let scale = asks(|w| w.window().scale_factor()).unwrap_or(1.0);
    let size = asks(|w| [w.get_wide(), w.get_tall()]).unwrap_or_default().map(|v| (v * scale).round() as i32);
    t.say(&format!("it's as big as it's drawn: {size:?} at {scale}, and really {first:?}"), [first[2] - first[0], first[3] - first[1]] == size);
    let mut screen = RECT::default();
    let _ = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut screen as *mut _ as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) };
    t.say(&format!("all of it is on the screen, whose room is {screen:?}"), first[0] >= screen.left && first[1] >= screen.top && first[2] <= screen.right && first[3] <= screen.bottom);
    writeln!(t.out, "         open, it's {:.1} MB in all", memory()).unwrap();

    // The button is 36 high, and its middle is 47 of footer, 14 of space, and 18 of button from the bottom.
    let button = || asks(|w| w.get_tall()).unwrap_or_default() - 79.0;
    click(100.0, button());
    t.comes("the button mutes", || made.get().mics[0].muted == Some(true) && head() == "Muted everywhere" && said("Muted"));
    click(100.0, button());
    t.comes("and unmutes", || made.get().mics[0].muted == Some(false) && head() == "1 app is listening");

    made.get().uses.push(using("EA SPORTS FC", "a", true));
    made.get().uses.push(using("Steam", "a", false));
    screens.handle().look();
    t.comes("two more apps show in the open panel", || head() == "2 apps are listening");
    t.comes("it grew upwards, and its bottom stayed", || rect().is_some_and(|r| r[3] == first[3] && first[1] - r[1] == (2.0 * 32.0 * scale).round() as i32));

    made.get().mics[0].muted = Some(true);
    screens.handle().look();
    t.comes("a mute by something else counts too", || head() == "Muted everywhere");
    screens.handle().mute_all(true);
    sleep(Duration::from_millis(100));
    made.get().mics[0].muted = Some(false);
    screens.handle().look();
    t.comes("an unmute by something else shows at once", || head() == "Something unmuted your mic" && said("Live Something unmuted your mic"));
    screens.handle().mute_all(false);

    click(200.0, button() + 53.5);
    t.comes("the slider sets the volume", || (0.3..0.8).contains(&made.get().volume));
    writeln!(t.out, "         to {:.2}", made.get().volume).unwrap();

    click(315.0, 21.0);
    t.comes("the ? opens the other page", || asks(|w| w.global::<panel::Mic>().get_more()) == Some(true));
    let kept = || std::fs::read_to_string(home.join("mic-muted.txt")).unwrap_or_default().contains("keep yes");
    let was = kept();
    click(100.0, 58.0);
    t.comes("\"Stay muted after a restart\" can be switched off", || was && !kept());
    key(Key::Escape);
    t.comes("Esc goes back", || asks(|w| w.global::<panel::Mic>().get_more()) == Some(false));
    key(Key::Escape);
    t.comes("and then closes it", || !panel::is_open());
    t.comes("the window is gone", || rect().is_none());

    made.get().uses.extend((1..=60).map(|i| using(&format!("App {i}"), "a", false)));
    screens.handle().open_panel();
    t.comes("with 63 apps it still opens", || head() == "2 apps are listening");
    t.comes("and stays on the screen", || rect().is_some_and(|r| r[1] >= screen.top && r[3] <= screen.bottom && r[3] - r[1] > 300));
    let tall = asks(|w| [w.get_room(), w.get_tall()]);
    writeln!(t.out, "         at {:?}, with room and height {tall:?}", rect()).unwrap();
    for _ in 0..12 {
        screens.handle().open_panel();
        sleep(Duration::from_millis(120));
    }
    t.say("open and shut six more times", panel::is_open());
    screens.handle().open_panel();
    t.comes("then shut", || !panel::is_open());
    sleep(Duration::from_millis(500));
    writeln!(t.out, "         after closing, {:.1} MB in all", memory()).unwrap();

    let heads = Arc::new(Mutex::new(vec![]));
    let h = heads.clone();
    let row = Row::start_made(Made::new(World::usual()), log.clone(), &home, move |w| h.lock().unwrap().push(w.head));
    t.comes("the row says what the icon says", || heads.lock().unwrap().last().is_some_and(|h: &String| h == "1 app is listening"));
    ask(Ask::Press);
    t.comes("its button mutes, through the icon", || made.get().mics[0].muted == Some(true) && heads.lock().unwrap().last().is_some_and(|h| h == "Muted everywhere"));
    drop(row);

    screens.handle().open_panel();
    t.comes("open again, for the end", || rect().is_some());
    let from = Instant::now();
    drop(screens);
    t.say(&format!("it ends with the panel open, in {} ms", from.elapsed().as_millis()), !panel::is_open());
    t.comes("and its window goes", || rect().is_none());
    t.say("and it stays muted", made.get().mics[0].muted == Some(true));
    let _ = std::fs::remove_dir_all(&home);
    for line in logged.lock().unwrap().iter() {
        writeln!(t.out, "  log    {line}").unwrap();
    }
    writeln!(t.out, "  {} wrong", t.wrong).unwrap();
    t.wrong.min(9) as u8
}
