//! Desk Control. What stays running is the tray icon, in tray.rs. The window is a process of its own that
//! lasts as long as the window does, so a closed window leaves nothing behind in memory.
//!
//! The window's look and layout are in ui/; this file joins them to the engine. Each light has a thread of its own, and one more does everything slower, so the window never waits.
#![windows_subsystem = "windows"]

mod app_icon;
mod background_priority;
mod brightness;
mod changes;
mod edge_bar;
mod editor;
mod files;
mod frame;
mod helpers;
mod last_word;
mod launchers;
mod mouse_tab;
mod open_apps;
mod panel;
mod pickers;
// Files called private-* never go in the public copy. See public/export.ps1.
#[cfg(all(feature = "jobs", not(feature = "try")))]
#[path = "private-panel-t3.rs"]
mod panel_t3;
mod pc_paint;
#[allow(dead_code)]
mod priority_process;
mod priority_rules;
mod radios;
mod remember;
mod rows;
mod scene;
mod screens;
mod single;
mod startup;
mod taskbar;
mod this_pc;
#[path = "../../tools/join/mod.rs"]
mod tools;
mod tray;
#[cfg(feature = "try")]
mod try_it;
mod windows_lighting;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::RecvTimeoutError;
#[cfg(test)]
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::Duration;

use desk_control::PRIVATE_BUILD;
use desk_control::aura::Order;
use desk_control::engine::{Engine, Outcome};
use desk_control::error::Result;
use desk_control::live::{Done, Event, Live};
use desk_control::look::{Light, LightId, LookFile};
use desk_control::onboard::Choices;
use desk_control::session::only_looking;
use desk_control::settings::{self, Settings};
use desk_control::takeover::{self, Takeover};
use desk_control::win_v::WinV;
use desk_mic::screens::{self as mic_screens, Row};
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{ComponentHandle, Weak};

use editor::{Editor, LightView};
use rows::{capital, model};
use this_pc::ThisPc;
use tools::steady;
use tray::dock_session::switch;

slint::include_modules!();

// Fixture-only counter. A property avoids a log write, a worker wakeup,
// or a message to the very thread that the idle test is measuring.
#[cfg(not(feature = "released"))]
fn count_look(hwnd: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetPropW, SetPropW};
    if !desk_control::fake::on() || std::env::var_os("DESK_TEST_COUNT_LOOKS").is_none() { return; }
    let name = windows_sys::w!("RockerFixtureLooks");
    // SAFETY: strictly our stand-in window. The property holds a count.
    unsafe { SetPropW(hwnd, name, (GetPropW(hwnd, name) as usize + 1) as _); }
}

/// Slower work that the window doesn't wait for. Colours don't go through here; they go straight to
/// each light's own thread.
enum Job {
    /// Look at the mouse now.
    LookAtMouse,
    QuickVisible(bool),
    /// PERMANENT. Save to the mouse's own memory: what was there, and what he wants there.
    Store(Choices, Choices),
    /// PERMANENT. Put back the copy that was made before a save.
    PutBack(PathBuf),
    /// Change the settings file the way the window's own copy was just changed, and log it if there's a note.
    Edit(Box<dyn Fn(&mut Settings) + Send>, Option<String>),
    WindowsLightingOff,
    Stop,
    /// A light finished changing, so note it down.
    Settled(LightId, Light, Result<Done>),
}

fn clock_ms() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis()
}

/// Where the time before the first picture goes. Only in a stand-in run, and written once the window is there to see.
#[cfg(not(feature = "released"))]
mod steps {
    use std::cell::RefCell;
    thread_local!(static SEEN: RefCell<Vec<(String, u128)>> = const { RefCell::new(Vec::new()) });
    fn now() -> u128 {
        std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_micros()
    }
    pub fn at(what: &str) {
        SEEN.with_borrow_mut(|s| if s.len() < 60 { s.push((what.into(), now())) });
    }
    pub fn event(e: &slint::winit_030::winit::event::WindowEvent) {
        if SEEN.with_borrow(|s| s.len() < 60) {
            at(&format!("{e:?}").split(|c: char| !c.is_alphanumeric()).next().unwrap_or_default().to_lowercase());
        }
    }
    pub fn said() -> String {
        SEEN.with_borrow(|s| s.iter().map(|(what, at)| format!("{what}={at}")).collect::<Vec<_>>().join(" "))
    }
}
#[cfg(feature = "released")]
mod steps {
    pub fn at(_: &str) {}
    pub fn event(_: &slint::winit_030::winit::event::WindowEvent) {}
}

fn main() {
    let main_ms = clock_ms();
    desk_control::place::guard_dlls();
    match std::env::args().nth(1).as_deref() {
        // A tool by its own shortcut in the Start menu: pc, disk, search, clipboard, volume, or mic.
        Some("--open") => match std::env::args().nth(2) {
            None => tray::run(tray::Start::Open),
            Some(word) => match tray::Tool::named(&word) {
                Some(tool) => tray::run(tray::Start::Tool(tool)),
                None => wrong_use(&format!("--open {word}")),
            },
        },
        // The tray also says when he asked, and then "last" is no page in particular.
        Some("--window") => window(None, std::env::args().nth(2).filter(|page| page != "last").map(|page| match page.as_str() {
            "pc" => 1,
            "jobs" => tray::JOBS_TAB,
            // From the tray, any other page by its number.
            page => page.parse().unwrap_or(0),
        }), std::env::args().nth(3).and_then(|at| at.parse().ok()), main_ms),
        Some("--panel") => {
            let mut at = std::env::args().skip(2).map(|n| n.parse().unwrap_or(0));
            window(Some((at.next().unwrap_or(0), at.next().unwrap_or(0))), Some(0), None, main_ms)
        }
        // From the page's own button, as administrator.
        Some(this_pc::END) => {
            // With administrator rights there's no window, so nothing needs a DLL from anywhere but Windows' own folder.
            desk_control::place::system_dlls_only();
            let done = this_pc::as_admin(&std::env::args().nth(2).unwrap_or_default());
            std::process::exit(done.is_err() as i32)
        }
        // From the switch in Setup, as administrator, and from install.ps1 -Uninstall.
        Some("--takeover") if PRIVATE_BUILD => {
            desk_control::place::system_dlls_only();
            let done = this_pc::take_over(std::env::args().nth(2).as_deref() == Some("on"));
            if let Err(e) = &done {
                Engine::new(None).log().line(&format!("FAILED Ctrl+Shift+Esc: {e}"));
            }
            std::process::exit(done.is_err() as i32)
        }
        // For the weekly upkeep, after a Windows update.
        Some("--check") => std::process::exit(check(&std::env::args().nth(2).unwrap_or_default())),
        Some("--scan") => {
            let args: Vec<_> = std::env::args().skip(2).collect();
            // Only Rocker's own scan children may rotate history. Resolve the path without creating it.
            let home = if args.iter().any(|a| a == "--owner") {
                desk_control::fake::folder().or_else(|| std::env::current_exe().ok().map(|exe| desk_control::place::home_for(&exe)))
            } else { None };
            std::process::exit(desk_tools::disk::run::command_for(&args, home.as_deref()))
        }
        Some("--help" | "-h") if std::env::args().len() == 2 => println!("{USAGE}"),
        Some("--version") if std::env::args().len() == 2 => println!("Rocker {}", env!("CARGO_PKG_VERSION")),
        #[cfg(feature = "try")]
        Some("--try") => {
            let [what, to] = [2, 3].map(|n| std::env::args().nth(n).unwrap_or_default());
            assert!(desk_control::fake::folder().is_some(), "only on stand-in lights");
            try_it::begin(&what, std::path::Path::new(&to));
            window(matches!(what.as_str(), "panel" | "quick-tray").then_some((1200, 900)), Some(0), None, main_ms)
        }
        // For install.ps1: put these settings in with his, and with "clips" after the file, turn clipboard history on.
        Some("--set") => {
            let engine = Engine::new(None);
            let file = std::env::args().nth(2).unwrap_or_default();
            let done = settings::add(engine.home(), std::path::Path::new(&file));
            if let Err(e) = &done {
                engine.log().line(&format!("FAILED to add settings: {e}"));
            }
            if done.is_ok() && std::env::args().nth(3).as_deref() == Some("clips") {
                let engine = Arc::new(engine);
                if let Err(e) = helpers::turn_clips_on(&engine) {
                    engine.log().line(&format!("FAILED clipboard opt-in after adding settings: {e}"));
                    std::process::exit(1);
                }
            }
            std::process::exit(done.is_err() as i32)
        }
        // "all" is from install.ps1, once the tray has gone: the auto-hide that the wide layout turned on goes back too.
        Some("--restore-taskbar") => {
            let all = std::env::args_os().nth(3).is_some_and(|arg| arg == "all");
            let ok = std::env::args_os().nth(2).is_some_and(|folder| {
                let folder = std::path::Path::new(&folder);
                tray::dock_session::rescue(folder) & (!all || edge_bar::rescue(folder))
            });
            std::process::exit(!ok as i32)
        }
        Some("--quit") => std::process::exit(!tray::quit() as i32),
        Some("--enable-mic-if-unset") if std::env::args().len() == 2 => {
            let engine = Engine::new(None);
            let done = settings::enable_mic_if_unset(engine.home());
            if let Err(e) = &done { engine.log().line(&format!("FAILED to set microphone default: {e}")); }
            std::process::exit(done.is_err() as i32);
        }
        Some("--tray") => tray::run(tray::Start::Quietly),
        Some("--sign-in") => tray::run(tray::Start::SignIn),
        // From the taskbar menu. These do the one thing and end.
        Some(taskbar::LOOK) if PRIVATE_BUILD => from_taskbar(|e| e.use_look(&std::env::args().nth(2).unwrap_or_default())),
        Some(taskbar::OFF) if PRIVATE_BUILD => from_taskbar(Engine::lights_off),
        // For install.ps1, when nothing would be left to unmute them with.
        Some("--mic-let-go") => {
            let engine = Arc::new(Engine::new(None));
            let log = engine.clone();
            let done = mic_screens::let_go(engine.home(), Arc::new(move |line| log.log().line(line)));
            engine.log().line(&match &done {
                Ok(()) => "ok mic: every microphone is unmuted".to_string(),
                Err(e) => format!("FAILED mic: {e}"),
            });
            std::process::exit(done.is_err() as i32)
        }
        // Only the tray takes the shortcut. Setup can also restore Windows after an interrupted tray.
        Some("--win-v") => {
            let engine = Engine::new(None);
            let win_v = WinV::new(engine.home());
            let arg = std::env::args().nth(2);
            let done = match arg.as_deref() {
                Some("on") => choose_win_v(&win_v, true),
                Some("off") => choose_win_v(&win_v, false),
                Some("restore") if desk_control::fake::on() || desk_control::place::protected() => win_v.restore(),
                _ => wrong_use("--win-v without on or off"),
            };
            if let Err(e) = &done { engine.log().line(&format!("FAILED Win+V: {e}")); }
            std::process::exit(done.is_err() as i32)
        }
        // From the search, for one file's picture: whatever Windows draws it with runs in this copy, which then ends.
        Some(desk_search::preview::APART) => {
            let [file, size] = [2, 3].map(|n| std::env::args().nth(n).unwrap_or_default());
            std::process::exit(desk_search::preview::draw_apart(&file, &size))
        }
        // For install.ps1 too.
        Some("--no-taskbar-menu") if PRIVATE_BUILD => std::process::exit(taskbar::remove().is_err() as i32),
        None => tray::run(tray::Start::Open),
        // A switch there isn't must never open his window: whoever sent it meant something else.
        Some(other) => wrong_use(other),
    }
    desk_control::log::flush();
}

/// Every way this program is started, by a person, by Windows, by `install.ps1`, or by itself.
#[cfg(not(feature = "jobs"))]
const USAGE: &str = "Rocker.exe                     open the window, on the page it was on last
Rocker.exe --open <tool>       open one tool: pc, jobs, disk, apps, search, clipboard, volume, or mic
Rocker.exe --tray              start by the clock, with no window
Rocker.exe --sign-in           start by the clock if enabled
Rocker.exe --quit              end the copy by the clock
Rocker.exe --check <tool>      see that one tool still works: pc, search, clipboard, mic, volume, disk, or apps
Rocker.exe --scan <folder>     add up a drive or folder (rocker-cli scan --help has the options)
Rocker.exe --set <file> [clips]  import settings (install.ps1)
Rocker.exe --mic-let-go        unmute every microphone it muted (install.ps1)
Rocker.exe --win-v on|off      use Win+V while the tray and Rocker clipboard history are on
Rocker.exe --thumbnail <file> <size>  draw one file's picture and write it out (the search)
It ends with 0 when that worked, 1 when it failed, and 2 for a switch there isn't.";

#[cfg(feature = "jobs")]
const USAGE: &str = "Rocker.exe                     open the window
Rocker.exe --open <tool>       open one tool: pc, jobs, disk, apps, search, clipboard, volume, or mic
Rocker.exe --tray              start by the clock, with no window
Rocker.exe --sign-in           the same, and put the lights back (the sign-in task)
Rocker.exe --quit              end the copy by the clock
Rocker.exe --check <tool>      see that one tool still works: pc, search, clipboard, mic, volume, disk, or apps
Rocker.exe --scan <folder>     add up a drive or folder (rocker-cli scan --help has the options)
Rocker.exe --set <file> [clips]  add the settings in a file to his (install.ps1)
Rocker.exe --mic-let-go        unmute every microphone it muted (install.ps1)
Rocker.exe --win-v on|off      use Win+V while the tray and Rocker clipboard history are on
Rocker.exe --no-taskbar-menu   take its menu off the taskbar (install.ps1)
Rocker.exe --thumbnail <file> <size>  draw one file's picture and write it out (the search)
It ends with 0 when that worked, 1 when it failed, and 2 for a switch there isn't.";

/// Nothing opens and nothing changes. It says how it's started, to whoever gave it somewhere to say it, and ends with 2.
fn wrong_use(switch: &str) -> ! {
    eprintln!("Rocker has no {switch}. Nothing was opened or changed.\n{USAGE}");
    std::process::exit(2)
}

/// Where the Storage page's scans are.
fn scans(home: &std::path::Path, history: Option<std::path::PathBuf>) -> desk_tools::disk::Kept {
    desk_tools::disk::Kept { own: desk_tools::disk::keep::folder(home), history: history.unwrap_or_default(), drive: desk_tools::disk::Drive::here() }
}

/// The same, for the self-check, when the settings can be read.
fn known_scans() -> Option<desk_tools::disk::Kept> {
    let engine = Engine::new(None);
    engine.settings().ok().map(|s| scans(engine.home(), s.disk_scans))
}

/// Whether one tool still works on this PC: 0 when it does, 1 when something it needs is missing, and 2 for a tool there
/// isn't. It says what it found, for whoever started it with somewhere to read that. No window, no lights, and nothing saved.
fn check(tool: &str) -> i32 {
    if tool == "search" {
        return desk_search::check::timed(|progress| {
            #[cfg(not(feature = "released"))]
            if let Some(folder) = desk_control::fake::folder() {
                return helpers::search_fixture::check(folder);
            }
            let config = desk_search::Config::standard(Engine::new(None).home());
            progress.run(&config, |line| println!("{line}")).code() as i32
        });
    }
    let most = 20;
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(most));
        println!("FAILED  it took more than {most} seconds");
        std::process::exit(1);
    });
    // Each tool has a line here, with a list of what it looked at.
    let looked = match tool {
        "pc" => desk_control::pc::check::all(),
        "volume" => desk_tools::sound::check(),
        // A new PC has no saved scans, and that's not a fault.
        "disk" if known_scans().is_some_and(|kept| !desk_tools::disk::set_up(&kept)) => {
            println!("not set up: C: hasn't been scanned yet. Open Storage and it starts by itself");
            return NOT_SET_UP;
        }
        // The live diagnostics enumerate installed apps, drive space and private browser folders.
        // A stand-in run checks the same data models without consulting those sources.
        #[cfg(not(feature = "released"))]
        "disk" if desk_control::fake::on() => {
            use desk_tools::disk::{day::Day, scan};
            let text = "== C:\\  (scanned in 1 s, loose files 1.0 GB)\nDONE 12:00:00\n";
            let ok = scan::read(Day::today(), text).is_ok_and(|s| s.total() == 1.0);
            vec![("Disk fixture", ok.then(|| "1 GB".into()).ok_or_else(|| "wrong total".into()))]
        }
        #[cfg(not(feature = "released"))]
        "apps" if desk_control::fake::on() => {
            use desk_tools::apps::{installed::Entry, list};
            let mut source = list::Found::default();
            source.entries.push(Entry { id: "example".into(), name: "Example".into(), bytes: Some(1 << 20), ..Default::default() });
            let ok = list::page(source).apps.len() == 1;
            vec![("Apps fixture", ok.then(|| "1 app".into()).ok_or_else(|| "wrong count".into()))]
        }
        #[cfg(not(feature = "released"))]
        "clipboard" if desk_control::fake::on() => {
            let ok = desk_clipboard::find::colour("rgb(255, 154, 46)") == Some([255, 154, 46, 255]);
            vec![("Clipboard fixture", ok.then(|| "colour read".into()).ok_or_else(|| "wrong colour".into()))]
        }
        "disk" => desk_tools::disk::check(&known_scans().unwrap_or_default()),
        "apps" => desk_tools::apps::check(),
        "clipboard" => desk_clipboard::check::all(),
        // It reads who has one open, and never opens one.
        "mic" => desk_mic::check(),
        _ => {
            println!("--check needs one of these after it: pc, search, clipboard, mic, volume, disk, or apps");
            return 2;
        }
    };
    for (what, went) in &looked {
        let (word, said) = went.as_ref().map_or_else(|e| ("FAILED", e), |ok| ("ok", ok));
        println!("{word:<8}{what}: {said}");
    }
    looked.iter().any(|(_, went)| went.is_err()) as i32
}

/// What --check ends with when a tool works, and he hasn't set it up. That isn't a fault.
pub const NOT_SET_UP: i32 = 78;

/// Only the tray knows which search shortcut Windows granted. Keep at most one follow-up
/// queued while it answers. The settings watcher supplies the sound shortcut separately.
fn connect_shortcuts(ui: &DeskWindow, read: impl Fn() -> Option<&'static str> + Send + 'static) {
    let (send, requests) = std::sync::mpsc::sync_channel(1);
    let asked = Arc::new(AtomicUsize::new(0));
    let latest = asked.clone();
    let window = ui.as_weak();
    thread::spawn(move || {
        while requests.recv().is_ok() {
            let mine = latest.load(Ordering::Relaxed);
            let words = read().unwrap_or_default();
            let current = latest.clone();
            let _ = steady::show(&window, move |ui| {
                let desk = ui.global::<Desk>();
                if current.load(Ordering::Relaxed) == mine && desk.get_search_words() != words {
                    desk.set_search_words(words.into());
                }
            });
        }
    });
    ui.global::<Desk>().on_setup_opened(move || {
        asked.fetch_add(1, Ordering::Relaxed);
        let _ = send.try_send(());
    });
}

/// Give the tray a moment to register after startup or a switch change.
fn show_search_words(ui: &DeskWindow, after: Duration) {
    let ui = ui.as_weak();
    slint::Timer::single_shot(after, move || {
        if let Some(ui) = ui.upgrade() { ui.global::<Desk>().invoke_setup_opened(); }
    });
}

fn from_taskbar(what: impl FnOnce(&Engine) -> Result<Vec<(LightId, Outcome)>>) {
    let engine = Engine::new(None);
    if let Err(e) = what(&engine) {
        engine.log().line(&format!("FAILED taskbar menu: {e}"));
    }
}

/// The note of what was running, for the Apps tab. The tray program keeps it, beside the log.
pub const OPENED: &str = "opened.txt";
/// https://learn.microsoft.com/windows/apps/develop/launch/launch-settings
const WINDOWS_STARTUP: &str = "ms-settings:startupapps";

// 5 is the Jobs request, which opens a section of Running now.
const QUICK: i32 = 6;
// Tabs 7 and 8 are requests to open Settings from the tray.
const FIND: i32 = 9;
const HISTORY: i32 = 10;

// Also covers requests from an existing tray or a registered window message.
fn tab_for_build(tab: i32) -> i32 {
    if matches!(tab, 0..=4 | QUICK | FIND | HISTORY | tray::SEARCH_TAB | tray::SETTINGS_TAB | tray::JOBS_TAB) { tab } else { 1 }
}

/// Validate page numbers from saved state and other processes.
fn set_page(desk: &Desk, page: i32) { desk.set_top(tab_for_build(page)); }

/// Whether a new window comes up on Running now. In the public build that's also the page under Settings, so it has to be running.
fn starts_on_pc(tab: i32) -> bool {
    matches!(tab, 1 | tray::JOBS_TAB) || !PRIVATE_BUILD && matches!(tab, tray::SEARCH_TAB | tray::SETTINGS_TAB)
}

#[cfg(all(test, not(feature = "jobs")))]
#[test]
fn public_navigation_defaults_to_this_pc_and_restores_available_pages() {
    assert_eq!(last_page(None, false, true), 1);
    assert_eq!(last_page(Some("jobs"), false, true), 1);
    assert_eq!(last_page(Some("jobs"), true, true), tray::JOBS_TAB);
    for tab in [-1, i32::MAX] {
        assert_eq!(tab_for_build(tab), 1);
    }
    for tab in [0, 1, 2, 3, 4, tray::JOBS_TAB, QUICK, tray::SEARCH_TAB, tray::SETTINGS_TAB] {
        assert_eq!(tab_for_build(tab), tab);
    }
}

/// Each page's name in window.txt.
const PAGES: [(&str, i32); 9] = [
    ("lights and mouse", 0),
    ("running now", 1),
    ("storage", 2),
    ("installed apps", 3),
    ("theme", 4),
    ("jobs", tray::JOBS_TAB),
    ("quick controls", QUICK),
    ("search", FIND),
    ("clipboard history", HISTORY),
];

/// The page he's on. Settings opens over a page, so then it's the one under it.
fn page_name(ui: &DeskWindow) -> &'static str {
    let top = ui.global::<Desk>().get_top();
    let tab = if top == 1 && ui.global::<Pc>().get_page() == "jobs" { tray::JOBS_TAB } else { top };
    PAGES.iter().find(|page| page.1 == tab).map_or("", |page| page.0)
}

/// The page he was on last, or the usual first one when it isn't in his list now.
fn last_page(name: Option<&str>, jobs: bool, apps: bool) -> i32 {
    let last = PAGES.iter().find(|page| Some(page.0) == name).map(|page| page.1);
    tab_for_build(last.filter(|&tab| (tab != tray::JOBS_TAB || jobs) && (tab != 3 || apps)).unwrap_or(if PRIVATE_BUILD { 0 } else { 1 }))
}

/// The window, or the small panel over the tray icon at `panel`. They're one program with one set of lights
/// behind it, so a switch or a slider does exactly the same thing in both.
/// `asked` is the page something named. Without one it's the page he was on last. `at` is when he asked, if that was before this
/// program began.
fn window(panel: Option<(i32, i32)>, asked: Option<i32>, at: Option<i32>, main_ms: u128) {
    let created = clock_ms().saturating_sub(desk_control::pc::check::age_ms() as u128);
    // A practice run must be able to distinguish a process that never got
    // through the loader from one that reached main but never drew a window.
    if panel.is_none() && let Some(home) = desk_control::fake::folder() {
        desk_control::log::Log::new(&home).line(&format!("window created={created} main={main_ms}"));
    }
    let asked = asked.map(tab_for_build);
    let waiting = std::time::Instant::now();
    let at = at.unwrap_or_else(single::began_at);
    let Some(_only) = single::claim(if panel.is_some() { "panel" } else { "window" }, asked, at) else {
        if panel.is_some() && tray::running().is_some() && !tray::panel_shows() {
            Engine::new(None).log().line("FAILED to open the panel: the last one never ended");
        }
        return;
    };
    if let Some(page) = asked {
        single::opens_on_page(page, at);
    }
    let lock_ms = waiting.elapsed().as_millis();
    steps::at("claimed");
    let engine = Engine::new(None);
    let settings = engine.settings();
    rocker_theme::set(&settings.as_ref().map(|s| s.theme.clone()).unwrap_or_default());
    steps::at("settings");
    // Settings and its search switch open over a page, and that's the one he was on too.
    let over = asked.filter(|tab| matches!(*tab, tray::SEARCH_TAB | tray::SETTINGS_TAB));
    #[cfg(feature = "jobs")]
    let has_jobs = settings.as_ref().is_ok_and(|s| !s.jobs_command.is_empty());
    #[cfg(not(feature = "jobs"))]
    let has_jobs = this_pc::jobs_file(engine.home()).is_some();
    let first_tab = asked.filter(|_| over.is_none()).unwrap_or_else(|| {
        let apps = settings.as_ref().is_ok_and(|s| s.show_apps());
        last_page(remember::Kept::read(engine.home()).page.as_deref(), has_jobs, apps)
    });
    let on_pc = starts_on_pc(first_tab);
    let page = panel.is_none().then(|| {
        let known = settings.as_ref().ok();
        #[cfg(feature = "jobs")]
        let jobs = known.map(|s| s.jobs_command.clone()).unwrap_or_default();
        #[cfg(not(feature = "jobs"))]
        let jobs = Vec::new();
        let watch = known.filter(|_| PRIVATE_BUILD).and_then(|s| s.watch_file.clone());
        ThisPc::start(engine.home().to_path_buf(), watch, jobs, has_jobs, on_pc)
    });
    steps::at("reader");
    let ui = match panel::dress(panel.is_some()).and_then(|_| DeskWindow::new()) {
        Ok(ui) => ui,
        Err(e) => {
            engine.log().line(&format!("FAILED window: {e}"));
            std::process::exit(1);
        }
    };
    steps::at("component");
    // A practice build can show the pages of the wide layout that aren't switched on yet, so one build draws them all.
    #[cfg(not(feature = "released"))]
    if desk_control::fake::folder().is_some() && let Ok(pages) = std::env::var("DESK_WIDE_PAGES") {
        let (built, asked) = (ui.global::<crate::Built>(), |page: &str| pages.split(',').any(|one| one == page));
        built.set_lights(built.get_lights() || asked("lights"));
        built.set_running(built.get_running() || asked("running"));
        built.set_jobs(built.get_jobs() || asked("jobs"));
        built.set_storage(built.get_storage() || asked("storage"));
        built.set_search(built.get_search() || asked("search"));
        built.set_clipboard(built.get_clipboard() || asked("clipboard"));
        built.set_settings(built.get_settings() || asked("settings"));
        built.set_apps(built.get_apps() || asked("apps"));
        built.set_theme(built.get_theme() || asked("theme"));
    }
    panel::follow_theme(&ui, panel.is_some());
    steps::at("theme");
    let known = settings.clone().unwrap_or_default();
    ui.global::<Pc>().set_has_jobs(has_jobs);
    let known_share = known.list_share;
    let home = engine.home().to_path_buf();
    let scans = scans(&home, known.disk_scans.clone());
    // What the tools log goes in the same file as the rest.
    let log: desk_tools::Log = {
        let file = desk_control::log::Log::new(&home);
        Arc::new(move |line| file.line(line))
    };
    let (jobs, inbox) = changes::channel();
    let closed = desk_control::session::closer();
    let live = {
        let (ui, jobs, log) = (ui.as_weak(), jobs.clone(), log.clone());
        Live::start(LightId::ALL.map(|id| (known.last.get(id).cloned(), known.setup(id))), move |event| {
            match &event {
                Event::Settled { id, light, result } => drop(jobs.send(Job::Settled(*id, light.clone(), result.clone()))),
                Event::Unread { why } => log(&format!("the memory lights weren't read: {why}")),
                _ => {}
            }
            tell(&ui, move |ui, editor| editor.heard(ui, event));
        })
    };
    let editor = Rc::new(Editor::new(ui.as_weak(), live, jobs, known));
    EDITOR.with(|e| *e.borrow_mut() = Some(editor.clone()));
    let desk = ui.global::<Desk>();
    desk.set_private_build(PRIVATE_BUILD);
    desk.set_version_label(concat!("Version ", env!("CARGO_PKG_VERSION")).into());
    desk.set_order_names(model(Order::ALL.iter().map(|o| o.name().into()).collect()));
    connect(&ui, &editor);
    if panel.is_none() && !cfg!(feature = "try") { connect_shortcuts(&ui, tray::search_words); }
    desk.set_dock_available(tray::dock_available());
    #[cfg(feature = "try")]
    if desk_control::fake::on() {
        desk.set_dock_available(std::env::var_os("TRY_NO_DOCK").is_none());
    }
    if desk.get_dock_available() {
        #[cfg(feature = "try")]
        if desk_control::fake::on() {
            taskbar(&ui, try_it::set_bar, |_| try_it::bar().map(|on| on as usize));
        } else {
            taskbar(&ui, tray::set_dock, tray::dock_row);
        }
        #[cfg(not(feature = "try"))]
        taskbar(&ui, tray::set_dock, tray::dock_row);
    }
    steps::at("editor");
    let radios = radios::connect(&ui);
    screens::connect(&ui);
    let open_apps = open_apps::Page::connect(&ui, &home);
    steps::at("radios");
    if panel.is_none() {
        background_priority::connect(&ui, &home);
    }
    let pages = panel.is_none().then(|| {
        #[cfg(not(feature = "released"))]
        if let Some(folder) = desk_control::fake::folder() {
            return Rc::new(tools::Pages::fixture(&ui, log.clone(), folder));
        }
        let at = desk_tools::apps::Where::here(home.join(OPENED));
        Rc::new(tools::Pages::new(&ui, log.clone(), scans, at, |folder| {
            if !std::path::Path::new(folder).is_dir() {
                return Err("That folder isn't there any more.".into());
            }
            desk_control::pc::act::open(folder, "", None, false).map_err(|e| capital(&e.to_string()))
        }))
    });
    steps::at("tools");
    // Until it's marked, the tray and a second start take the window for one that's still opening.
    let marked = Rc::new(Cell::new(false));
    let mark = {
        let marked = marked.clone();
        let timing = log.clone();
        move || {
            if marked.get() || !single::on_screen() { return; }
            if panel.is_some() {
                marked.set(true);
                tray::panel_shown();
            } else if single::mark() {
                marked.set(true);
                let visible = clock_ms();
                tray::ask("shown");
                timing(&format!("window created={created} main={main_ms} lock_ms={lock_ms} visible={visible}"));
                #[cfg(not(feature = "released"))]
                if desk_control::fake::on() { timing(&format!("window steps {}", steps::said())); }
            }
        }
    };
    if let Some(page) = &page {
        if !cfg!(feature = "try") {
            steps::at("connected");
            panel::remember(&ui, &home, log.clone());
            steps::at("sized");
        }
        set_page(&desk, on_pc as i32);
        let (window, pc, tools, theme) = (ui.as_weak(), page.clone(), pages.clone(), editor.clone());
        desk.set_has_pc_map(files::pc_map().is_some());
        desk.set_has_library(files::library());
        desk.set_has_roadmap(files::roadmap());
        desk.set_has_calendar(files::calendar());
        let map_window = ui.as_weak();
        desk.on_open_pc_map(move |view| {
            let Some(ui) = map_window.upgrade() else { return };
            match files::open_pc_map(view.as_str()) {
                Ok(here) => {
                    ui.global::<Desk>().set_has_pc_map(here);
                    ui.global::<Desk>().set_has_library(files::library());
                    ui.global::<Desk>().set_has_roadmap(files::roadmap());
                    ui.global::<Desk>().set_has_calendar(files::calendar());
                }
                Err(e) => message(&ui, &format!("Couldn't open the {}. {e}", view), true),
            }
        });
        desk.on_window_do(|what| {
            if what == "quit" && tray::running().is_some() { return tray::ask("quit"); }
            if let Some(w) = single::ours() { frame::window_do(w, &what); }
        });
        let picker = pickers::connect(&ui);
        desk.on_top_picked(move |n| {
            let Some(ui) = window.upgrade() else { return };
            if ui.global::<Desk>().get_mouse_test() { theme.mouse_test(&ui, false); }
            let n = tab_for_build(n);
            if n == tray::SEARCH_TAB {
                let desk = ui.global::<Desk>();
                // Already there, and asking again would close it.
                if desk.get_panel() != "setup" || desk.get_launcher() != "search" { navigate(&ui, Some(Layer::Setup("search"))); }
                desk.set_setup_tab(2);
                return;
            }
            if n == tray::SETTINGS_TAB {
                if ui.global::<Desk>().get_panel() != "setup" { navigate(&ui, Some(Layer::Setup("list"))); }
                return;
            }
            let jobs = n == tray::JOBS_TAB;
            let n = if jobs { 1 } else { n };
            let desk = ui.global::<Desk>();
            let was = desk.get_top();
            if !PRIVATE_BUILD && n == 0 && !desk.get_recording() && !desk.get_mouse_test() {
                desk.set_controls_open(false);
            }
            if desk.get_panel() != "" { desk.set_panel("".into()); }
            if !jobs && !(n == 1 && ui.global::<Pc>().get_page() == "jobs")
                && route(Layer::Page(was), Some(Layer::Page(n))) == Move::Focus {
                if matches!(n, FIND | HISTORY) { picker(&ui, n); } else { ui.invoke_regain(); }
                return;
            }
            if was == QUICK {
                ui.global::<Volume>().invoke_close();
                #[cfg(feature = "jobs")]
                if ui.global::<Waiting>().get_choosing() { ui.global::<Waiting>().invoke_close(); }
                desk.invoke_select(desk.get_quick_previous());
            }
            // The tray always controls the whole desk, even when one device was selected before.
            if n == QUICK {
                desk.set_quick_previous(desk.get_selected());
                desk.invoke_select(0);
                ui.global::<Mic>().set_first(0);
                ui.global::<Mic>().set_expanded(true);
                ui.global::<Volume>().set_page(true);
            }
            picker(&ui, n);
            set_page(&desk, n);
            // Route before waking the worker so returning to Performance
            // doesn't restart a Jobs read that was cancelled on departure.
            if n == 1 && !jobs {
                ui.global::<Pc>().invoke_page_picked("apps".into());
            }
            let quick = n == QUICK && ui.global::<Wide>().get_on();
            pc.show_view((n == 1 || quick) && !ui.window().is_minimized() && !ui.get_under_settings(), quick);
            if jobs {
                pc.show_jobs();
            }
            tools.iter().for_each(|t| t.seen(n, true));
            panel::changed();
            if !matches!(n, FIND | HISTORY) { ui.invoke_regain(); }
        });
        if let Some(share) = known_share {
            ui.global::<Pc>().set_share(share);
        }
        let save = editor.clone();
        page.connect(&ui, move |share| save.send(Job::Edit(Box::new(move |s| s.list_share = Some(share)), None)));
        if first_tab == tray::JOBS_TAB {
            page.show_jobs();
        }
        let window = ui.as_weak();
        let mouse = editor.clone();
        let mut clicks = panel::Clicks::default();
        let mut keys = slint::winit_030::winit::keyboard::ModifiersState::empty();
        // Before the first picture, so Windows' own bar never shows.
        let shown = mark.clone();
        let mut presses = desk_search::stage::Presses::default();
        ui.window().on_winit_window_event(move |surface, event| {
            presses.event(surface, event);
            let Some(ui) = window.upgrade() else { return EventResult::Propagate };
            if let Some(w) = single::ours() && !ui.global::<Desk>().get_own_title() {
                frame::attach(&ui, w);
                panel::full_again(w);
            }
            steps::event(event);
            shown();
            use slint::winit_030::winit::event::WindowEvent;
            if matches!(event, WindowEvent::RedrawRequested) {
                pickers::drawing();
                desk_search::stage::clear_frame(ui.global::<Desk>().get_top() == FIND && ui.global::<Finder>().get_asking_clear());
            }
            if desk_search::stage::pointer_press(event) && ui.global::<Desk>().get_top() == HISTORY {
                ui.global::<History>().set_waiting(false);
            }
            if let WindowEvent::ModifiersChanged(modifiers) = event { keys = modifiers.state(); }
            if matches!(event, WindowEvent::Focused(false)) { keys = Default::default(); }
            if matches!(event, WindowEvent::Focused(true)) {
                let desk = ui.global::<Desk>();
                desk.set_has_pc_map(files::pc_map().is_some());
                desk.set_has_library(files::library());
                desk.set_has_roadmap(files::roadmap());
                desk.set_has_calendar(files::calendar());
                // Programs were opened and closed while this window was behind them.
                if desk.get_top() == FIND && !desk.get_panel_only() { ui.global::<Finder>().invoke_refresh(); }
                if desk.get_top() == HISTORY && !desk.get_panel_only() { ui.global::<History>().invoke_refresh(); }
            }
            // A full-size window keeps its pixels when the scaling changes, so Windows doesn't say its size again. Slint would go on
            // with its old one and take the picture for bigger than it is, which ended Rocker, or smaller. With a scaling of
            // its own, Slint doesn't take the new one, so its size is still right.
            if let WindowEvent::ScaleFactorChanged { scale_factor, .. } = event && std::env::var("SLINT_SCALE_FACTOR").is_err() {
                let size = ui.window().size().to_logical(*scale_factor as f32);
                ui.window().dispatch_event(slint::platform::WindowEvent::Resized { size });
            }
            panel::keep_to_screen(&ui, event);
            if clicks.repeat(&ui, event) { return EventResult::PreventDefault; }
            if mouse.mouse_test_event(&ui, event, keys) { return EventResult::PreventDefault; }
            panel::note_press(event);
            if matches!(event, WindowEvent::RedrawRequested) { pickers::drawn(&ui); }
            EventResult::Propagate
        });
    }
    if PRIVATE_BUILD { connect_takeover(&ui); }
    connect_win_v(&ui, engine.home());
    let window = ui.as_weak();
    desk.on_windows_own(move || {
        if let (Err(e), Some(ui)) = (takeover::open_windows_own(""), window.upgrade()) {
            message(&ui, &capital(&e.to_string()), true);
        }
    });
    let window = ui.as_weak();
    desk.on_device_settings(|kind| {
        files::open_settings(match kind.as_str() {
            "Mouse" | "Touchpad" => "ms-settings:mousetouchpad",
            "Keyboard" | "Keypad" => "ms-settings:easeofaccess-keyboard",
            _ => "ms-settings:connecteddevices",
        });
    });
    desk.set_controls_open(PRIVATE_BUILD);
    let inventory = ui.as_weak();
    desk.on_discover(move || {
        let Some(ui) = inventory.upgrade() else { return };
        let d = ui.global::<Desk>();
        if d.get_scanning() { return }
        d.set_scanning(true);
        let target = ui.as_weak();
        thread::spawn(move || {
            let mut found = desk_control::hid::connected();
            if desk_control::session::is_offered(LightId::Ram) {
                found.push(desk_control::hid::Peripheral { name: "Memory lights".into(), kind: "Helper installed", control: 5 });
            }
            let _ = target.upgrade_in_event_loop(move |ui| {
                let desk = ui.global::<Desk>();
                let known = found.iter().any(|p| p.control > 0);
                let items = found.into_iter().map(|p| Peripheral {
                    name: p.name.into(), kind: p.kind.into(), control: p.control,
                }).collect::<Vec<_>>();
                rows::refresh(&desk.get_connected(), &items).unwrap_or_else(|| desk.set_connected(model(items)));
                if !known && !desk.get_painting() && desk.get_selected() == 0 { desk.set_controls_open(false); }
                desk.set_scanned(true);
                desk.set_scanning(false);
            });
        });
    });
    desk.on_windows_startup(move || {
        if let (Err(e), Some(ui)) = (desk_control::pc::act::open(WINDOWS_STARTUP, "", None, false), window.upgrade()) {
            message(&ui, &capital(&e.to_string()), true);
        }
    });
    steps::at("wired");
    editor.settings_read(&ui, settings, 0);
    editor.show(&ui);
    steps::at("shown");
    // Only an open Quick controls page or tray panel subscribes to live readings.
    let _sound = panel.map(|at| {
        desk.set_search_words(std::env::args().nth(4).unwrap_or_default().into());
        panel::close_when_left(&ui);
        radios.put(&ui);
        let room = panel::room(&ui, at);
        ui.global::<Mic>().set_compact(true);
        if !cfg!(feature = "try") { desk.on_remeasure(tools::volume::remeasure); }
        tools::panel(&ui, log.clone(), !desk_control::fake::on(), move |ui| panel::measure(ui, room), move |ui| panel::place(ui, at))
    });
    let (mut mixer, mut microphone) = (Reader::new(), Reader::new());
    let mut following = false;
    let follow = editor.clone();
    #[cfg(all(feature = "jobs", not(feature = "try")))]
    let mut chats = None;
    let window = ui.as_weak();
    desk.on_read_quick(move |visible| {
        if cfg!(feature = "try") { return; }
        let Some(ui) = window.upgrade() else { return };
        let desk = ui.global::<Desk>();
        if !visible && !desk.get_dock_upgrade().is_empty() { desk.set_dock_upgrade("".into()); }
        if following != visible {
            following = visible;
            follow.send(Job::QuickVisible(visible));
        }
        let volume = ui.global::<Volume>();
        if !visible && !desk.get_panel_only() && volume.get_ready() {
            // If Windows' sound service is stuck when he comes back, old levels mustn't look like live ones.
            volume.set_ready(false);
            volume.set_has_output(false);
            volume.set_apps(Default::default());
            let mic = ui.global::<Mic>();
            mic.set_head("Checking microphones…".into());
            mic.set_button("".into());
            mic.set_lines(Default::default());
        }
        microphone.update(visible && desk.get_mic(), |active| mic_row(&ui, log.clone(), &home, active));
        mixer.update(visible && !desk.get_panel_only(), |active| {
            let volume = ui.global::<Volume>();
            volume.set_ready(false);
            volume.set_has_output(false);
            tools::volume::start_while(&ui, log.clone(), active).0
        });
        #[cfg(all(feature = "jobs", not(feature = "try")))]
        if visible {
            chats.get_or_insert_with(|| {
                let log = log.clone();
                panel_t3::start(&ui, move |line| log(line))
            });
        } else {
            chats = None;
        }
    });
    if panel.is_some() { desk.invoke_read_quick(true); }
    #[cfg(feature = "try")]
    desk.set_dock_known(true);
    let paused = Arc::new(AtomicBool::new(false));
    let worker = {
        let (ui, paused) = (ui.as_weak(), paused.clone());
        thread::spawn(move || work(engine, inbox, ui, paused, panel.is_none()))
    };
    if panel.is_none() {
        show_search_words(&ui, Duration::from_millis(400));
        // Search also runs for Rocker's taskbar, so its page needs to know before Quick controls has been opened.
        desk.invoke_check_dock();
    }
    steps::at("dock");
    // No reading from the devices while nobody can see the window.
    let watch = slint::Timer::default();
    let mut cover = frame::Cover::default();
    let mut on_lights = false;
    let discovery = slint::Timer::default();
    let (window, pause, pc, tools) = (ui.as_weak(), editor.clone(), page.clone(), pages.clone());
    desk.on_observe_window(move || {
        mark();
        if let Some(ui) = window.upgrade() {
            let d = ui.global::<Desk>();
            let top = d.get_top();
            // The layout asks for this too, when it changes.
            if let Some(w) = single::ours() { frame::look_at_bar(w); }
            // WM_SIZE precedes the toolkit's own minimized flag.
            let minimized = single::ours().map_or_else(|| ui.window().is_minimized(), |w| {
                #[cfg(not(feature = "released"))]
                count_look(w);
                // SAFETY: query our own top-level window on its thread.
                unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsIconic(w) != 0 }
            });
            let front = !minimized && single::in_front();
            let listening = cover.listen(panel.is_none() && !minimized && !front && d.get_own_title());
            let gone = minimized || panel.is_none() && !front && single::covered();
            let resumed = d.get_asleep() && !gone;
            d.set_asleep(gone);
            // Quick in the wide layout has the open apps and three readings on it.
            let quick = panel.is_none() && top == QUICK && ui.global::<Wide>().get_on();
            let on_pc = top == 1 || quick;
            // Wide Settings fills the desk. Desktop Settings leaves the page in view.
            let hidden = gone || ui.get_under_settings();
            let away = hidden || !matches!(top, 0 | QUICK) || top == 0 && !d.get_controls_open();
            if !hidden && top == 0 && panel.is_none() && (!d.get_controls_open() || !d.get_scanned()) {
                if !discovery.running() {
                    d.invoke_discover();
                    let weak = ui.as_weak();
                    discovery.start(slint::TimerMode::Repeated, Duration::from_secs(5), move || {
                        if let Some(ui) = weak.upgrade() {
                            let desk = ui.global::<Desk>();
                            if !desk.get_controls_open() && desk.get_top() == 0 && !desk.get_asleep() { desk.invoke_discover(); }
                        }
                    });
                }
            } else { discovery.stop() }
            d.invoke_read_quick(!hidden && (top == QUICK || panel.is_some()));
            // Covering or minimizing the window isn't leaving the page, so uncovering it doesn't read the memory again.
            if !gone && on_lights != (panel.is_none() && top == 0 && d.get_controls_open()) {
                on_lights = !on_lights;
                pause.live.lights_page(on_lights);
            }
            if paused.swap(away, Ordering::Relaxed) != away {
                pause.live.pause(away);
                if !away { pause.send(Job::LookAtMouse); }
            }
            open_apps.seen(quick && !gone && d.get_panel() != "setup");
            if let Some(pc) = &pc {
                pc.show_view(on_pc && !hidden, quick);
            }
            tools.iter().for_each(|t| t.seen(top, front));
            if !gone { pause.follow_windows(&ui); }
            if resumed {
                if !hidden && (top == QUICK || panel.is_some()) { d.invoke_check_radios(); }
                if top == QUICK || d.get_panel() == "setup" { d.invoke_check_dock(); }
                if ui.get_under_settings() || d.get_panel() == "setup" && d.get_setup_tab() == 2 { d.invoke_setup_opened(); }
            }
            // No location hook: Windows also sends one for each cursor
            // move. Check for silent moves only while we're behind. A
            // visible Quick panel may still need to restart its readers.
            let interval = if panel.is_none() && !d.get_own_title() {
                Some(Duration::from_millis(250)) // no native frame to hear a restore
            } else if minimized {
                None
            } else if !listening || panel.is_some() {
                Some(Duration::from_millis(250))
            } else if !front {
                Some(Duration::from_secs(1))
            } else if top == QUICK && !hidden {
                Some(Duration::from_millis(250))
            } else {
                None
            };
            if let Some(interval) = interval {
                if !watch.running() {
                    let window = ui.as_weak();
                    watch.start(slint::TimerMode::Repeated, interval, move || {
                        if let Some(ui) = window.upgrade() { ui.global::<Desk>().invoke_observe_window(); }
                    });
                } else if watch.interval() != interval {
                    watch.set_interval(interval);
                }
            } else {
                watch.stop();
            }
        }
    });
    let initial = ui.as_weak();
    slint::Timer::single_shot(Duration::ZERO, move || {
        if let Some(ui) = initial.upgrade() { ui.global::<Desk>().invoke_observe_window(); }
    });
    if let (true, Some(page)) = (on_pc, &page) {
        page.first(&ui);
    }
    if panel.is_none() && !matches!(first_tab, 0 | 1 | tray::JOBS_TAB) {
        // Before the first picture. It used to come up on the lights and change a quarter of a second later, under his pointer.
        desk.invoke_top_picked(first_tab);
    }
    if let Some(over) = over {
        desk.invoke_top_picked(over);
    }
    steps::at("run");
    // The panel shows itself, once it knows how tall it is.
    let _ = if panel.is_some() { slint::run_event_loop() } else { ui.run() };
    edge_bar::leave();
    // Nobody sees what a device still has to answer, and the next window waits for this program to end.
    closed();
    pages.iter().for_each(|p| p.finish());
    page.iter().for_each(|p| p.finish());
    // Send and check what's still waiting, then let the other thread write it down and end.
    editor.live.finish();
    editor.send(Job::Stop);
    let _ = worker.join();
    // An old colour can still be saved right up to the join. Only now may a new panel read and change settings.
    if panel.is_some() { _only.panel_finished(); }
}

fn choose_win_v(choice: &WinV, on: bool) -> desk_control::error::Result<()> {
    choice.choose(on)?;
    if tray::running().is_some() {
        tray::ask("settings");
    } else if !on && (desk_control::fake::on() || desk_control::place::protected()) {
        choice.restore()?;
    }
    Ok(())
}

fn connect_win_v(ui: &DeskWindow, home: &std::path::Path) {
    let desk = ui.global::<Desk>();
    desk.set_win_v(WinV::new(home).on());
    let (window, home) = (ui.as_weak(), home.to_path_buf());
    desk.on_flip_win_v(move || {
        let Some(ui) = window.upgrade() else { return };
        let win_v = WinV::new(&home);
        let done = choose_win_v(&win_v, !win_v.on());
        let desk = ui.global::<Desk>();
        desk.set_win_v(win_v.on());
        desk.set_win_v_needs_history(win_v.on() && !desk_clipboard::keep::Settings::enabled_in(&home.join("clips")));
        if let Err(e) = done { message(&ui, &capital(&e.to_string()), true); }
    });
}

fn connect_takeover(ui: &DeskWindow) {
    let desk = ui.global::<Desk>();
    desk.set_can_take_over(this_pc::can_take_over());
    let takes_over = || matches!(Takeover::default().state(), Ok(takeover::State::On));
    desk.set_takes_over(takes_over());
    let window = ui.as_weak();
    desk.on_take_over(move || {
        let ui = window.clone();
        let on = !ui.upgrade().is_some_and(|ui| ui.global::<Desk>().get_takes_over());
        thread::spawn(move || {
            let done = this_pc::ask_to_take_over(on);
            tell(&ui, move |ui, _| {
                ui.global::<Desk>().set_takes_over(matches!(Takeover::default().state(), Ok(takeover::State::On)));
                if let Err(e) = done {
                    message(ui, &capital(&e.to_string()), true);
                }
            });
        });
    });
}

fn confirmed_state(wanted: bool, reply: std::result::Result<bool, &str>, current: Option<usize>) -> Option<usize> {
    current.or_else(|| (reply == Ok(wanted)).then_some(wanted as usize))
}

fn switch_result(
    wanted: bool,
    reply: std::result::Result<bool, &str>,
    current: Option<usize>,
) -> String {
    let status = match current {
        Some(switch::ROCKER) if !wanted => "Rocker’s taskbar is on.",
        Some(switch::WINDOWS) if wanted => "Windows’ taskbar is on.",
        // The tray owns pending, recovery, and saved-choice messages.
        Some(_) => return String::new(),
        None => "Checking again…",
    };
    let reason = reply.err().unwrap_or("The switch didn’t finish.");
    format!("{reason} {status}")
}

#[test]
fn switch_uses_the_reply_or_checks_again_after_failure() {
    for actual in [false, true] {
        assert_eq!(confirmed_state(actual, Ok(actual), None), Some(actual as usize));
        assert_eq!(confirmed_state(actual, Ok(!actual), None), None);
        assert_eq!(confirmed_state(actual, Ok(actual), Some(switch::RESTORE)), Some(switch::RESTORE));
        for reply in [Err("Another app is using Ctrl+Alt+D."), Ok(actual)] {
            let text = switch_result(!actual, reply, Some(actual as usize));
            assert!(text.contains(if actual { "Rocker’s taskbar" } else { "Windows’ taskbar" }));
        }
    }
    assert_eq!(switch_result(true, Err("No reply."), None), "No reply. Checking again…");
    for code in [switch::WAITING, switch::RETRYING, switch::RESTORE, switch::DELAYED, switch::UNSAVED] {
        assert!(switch_result(true, Ok(false), Some(code)).is_empty());
        assert!(!switch::notice(code).is_empty());
    }
}

fn show_taskbar(ui: &DeskWindow, state: Option<usize>, reply: Option<String>) {
    let d = ui.global::<Desk>();
    let Some(code) = state else {
        d.set_dock_known(false);
        d.set_dock_error(reply.unwrap_or_else(|| "Rocker’s taskbar didn’t answer. Checking again…".into()).into());
        return;
    };
    let active = matches!(code, switch::ROCKER | switch::DELAYED);
    let pending = matches!(code, switch::WAITING | switch::RETRYING | switch::STARTING | switch::RESUMING);
    let restoring = matches!(code, switch::RESTORE | switch::DELAYED);
    if let Some(error) = reply {
        d.set_dock_error(error.into());
    } else if !d.get_dock_known() || active != d.get_dock_enabled() || d.get_dock_pending() || d.get_dock_restoring() {
        d.set_dock_error("".into());
    }
    if code == switch::UPGRADE {
        d.set_dock_upgrade(switch::notice(code).into());
    } else if code != switch::WINDOWS {
        d.set_dock_upgrade("".into());
    }
    if code > switch::ROCKER {
        d.set_dock_error(if pending || code == switch::RESTORE || code == switch::UPGRADE {
            "".into()
        } else {
            switch::notice(code).into()
        });
    }
    d.set_dock_note(if pending || restoring { switch::notice(code).into() } else { "".into() });
    d.set_dock_pending(pending);
    d.set_dock_restoring(restoring);
    d.set_dock_enabled(active);
    d.set_dock_known(true);
}

// Decision (28 December 2026): changing taskbars isn’t navigation. A reply, even a
// late one, only changes this row. The tray owns both the truth and the handover.
fn taskbar(
    ui: &DeskWindow,
    set: fn(bool) -> std::result::Result<bool, &'static str>,
    read: fn(bool) -> Option<usize>,
) {
    let desk = ui.global::<Desk>();
    let weak = ui.as_weak();
    desk.on_switch_dock(move |wanted| {
        let Some(ui) = weak.upgrade() else { return };
        let d = ui.global::<Desk>();
        if !d.get_dock_known() || d.get_dock_busy() || d.get_dock_selected() == wanted { return; }
        d.set_dock_upgrade("".into());
        d.set_dock_error("".into());
        d.set_dock_request(d.get_dock_request().wrapping_add(1));
        d.set_dock_busy(true);
        let window = ui.as_weak();
        let started = thread::Builder::new().name("taskbar".into()).spawn(move || {
            let reply = set(wanted);
            let state = confirmed_state(wanted, reply, read(false));
            let error = switch_result(wanted, reply, state);
            let _ = steady::show(&window, move |ui| {
                show_taskbar(&ui, state, Some(error));
                ui.global::<Desk>().set_dock_busy(false);
            });
        });
        if started.is_err() {
            d.set_dock_error("Couldn’t switch taskbars. Try again.".into());
            d.set_dock_busy(false);
        }
    });
    let weak = ui.as_weak();
    desk.on_check_dock(move || {
        let Some(ui) = weak.upgrade() else { return };
        let d = ui.global::<Desk>();
        if d.get_dock_busy() || d.get_dock_reading() { return; }
        d.set_dock_reading(true);
        let generation = d.get_dock_request();
        let quick = (d.get_quick() || d.get_panel_only()) && d.get_panel() != "setup" && !ui.window().is_minimized();
        let window = ui.as_weak();
        if thread::Builder::new().name("taskbar-state".into()).spawn(move || {
            let actual = read(quick);
            let _ = steady::show(&window, move |ui| {
                let d = ui.global::<Desk>();
                d.set_dock_reading(false);
                if !d.get_dock_busy() && generation == d.get_dock_request() {
                    show_taskbar(&ui, actual, None);
                    if quick && actual == Some(switch::UPGRADE) && ui.window().is_visible() && !ui.window().is_minimized()
                        && (d.get_quick() || d.get_panel_only()) && d.get_panel() != "setup"
                    {
                        tray::taskbar_upgrade_shown();
                    }
                }
            });
        }).is_err() {
            d.set_dock_reading(false);
            d.set_dock_known(false);
            d.set_dock_error("Couldn’t check the taskbar. Trying again…".into());
        }
    });
}

// The Windows readers join their threads on drop. Never wait for that on the UI
// thread. A quick return waits for the previous reader on the next visibility
// tick, and any last queued readings are ignored as soon as we leave.
struct Reader<T> {
    current: Option<(T, Arc<AtomicBool>)>,
    stopping: Option<thread::JoinHandle<()>>,
}

impl<T: Send + 'static> Reader<T> {
    fn new() -> Self { Self { current: None, stopping: None } }

    fn update(&mut self, visible: bool, start: impl FnOnce(Arc<AtomicBool>) -> T) {
        if !visible {
            if let Some((reader, active)) = self.current.take() {
                active.store(false, Ordering::Release);
                self.stopping = Some(thread::spawn(move || drop(reader)));
            }
        } else if self.current.is_none() && self.stopping.as_ref().is_none_or(|stop| stop.is_finished()) {
            self.stopping = None;
            let active = Arc::new(AtomicBool::new(true));
            self.current = Some((start(active.clone()), active));
        }
    }
}

#[test]
fn a_stopping_reader_never_blocks_the_window_or_overlaps_its_replacement() {
    struct Wait(Receiver<()>);
    impl Drop for Wait {
        fn drop(&mut self) { let _ = self.0.recv_timeout(Duration::from_secs(3)); }
    }
    let (release, wait) = channel();
    let mut reader = Reader::new();
    reader.update(true, |_| Wait(wait));
    let active = reader.current.as_ref().unwrap().1.clone();
    reader.update(false, |_| unreachable!());
    assert!(!active.load(Ordering::Acquire));
    reader.update(true, |_| panic!("reader restarted before shutdown"));
    release.send(()).unwrap();
    reader.stopping.take().unwrap().join().unwrap();
    reader.update(true, |_| Wait(channel().1));
    assert!(reader.current.is_some());
}

/// The panel's line for the microphones. It only reads. The tray program does the muting, because it's still there when the
/// panel has closed.
fn mic_row(ui: &DeskWindow, log: desk_mic::Log, home: &std::path::Path, active: Arc<AtomicBool>) -> Row {
    let mic = ui.global::<Mic>();
    mic.set_head("Checking microphones…".into());
    mic.set_button("".into());
    mic.set_lines(Default::default());
    mic.set_muted(mic_screens::left_muted(home));
    let weak = ui.as_weak();
    mic.on_settings(move |x, y| {
        let Some(ui) = weak.upgrade() else { return };
        let at = ui.window().position();
        let scale = ui.window().scale_factor();
        let anchor = mic_screens::Ask::Settings(at.x + (x * scale).round() as i32, at.y + (y * scale).round() as i32);
        if !mic_screens::try_ask(anchor) { message(&ui, "Couldn’t open mic settings.", true); }
    });
    let weak = ui.as_weak();
    mic.on_press(move || {
        if !mic_screens::try_ask(mic_screens::Ask::Press) && let Some(ui) = weak.upgrade() {
            message(&ui, "The mic controls aren’t running. Mute didn’t change.", true);
        }
    });
    let ui = ui.as_weak();
    Row::start(log, home, move |words| {
        let active = active.clone();
        let _ = steady::show(&ui, move |ui| {
            if !active.load(Ordering::Acquire) { return; }
            let mic = ui.global::<Mic>();
            mic.set_muted(words.muted);
            mic.set_tone(mic_screens::panel::tone(words.tone));
            use mic_screens::words::Dot;
            let mut lines: Vec<_> = words.lines.iter().filter(|l| l.dot != Dot::Closed).collect();
            lines.sort_by_key(|l| l.dot != Dot::Listening);
            let head = match (words.tone, lines.first()) {
                (mic_screens::words::Tone::Bad, Some(first)) if words.head == "1 app is listening" => format!("{} is using the mic", first.name),
                _ => words.head,
            };
            mic.set_head(head.into());
            mic.set_sub(words.sub.into());
            steady::fill(mic.get_lines(), lines.into_iter().map(|l| {
                let icon = if desk_control::fake::on() { None } else { l.program.as_deref().and_then(mic_screens::panel::picture) };
                MicLine { name: l.name.as_str().into(), says: l.says.as_str().into(), dot: l.dot as i32, has_icon: icon.is_some(), icon: icon.unwrap_or_default() }
            }).collect(), |m| mic.set_lines(m));
            mic.set_button(words.button.into());
        });
    })
}

/// Say something to the window from another thread.
fn tell(ui: &Weak<DeskWindow>, what: impl FnOnce(&DeskWindow, &Editor) + Send + 'static) {
    let _ = steady::show(&ui, move |ui| {
        if let Some(editor) = EDITOR.with(|e| e.borrow().clone()) {
            what(&ui, &editor);
        }
    });
}

// Log lines and history snapshots share the settings directory. Ignore
// their notifications before querying the mouse or parsing settings.
// Check both names because an old installation may still use profile.json.
fn settings_stamp(home: &std::path::Path) -> Option<(bool, std::time::SystemTime, u64)> {
    for (old, file) in [(false, "settings.json"), (true, "profile.json")] {
        match std::fs::metadata(home.join(file)) {
            Ok(m) => return Some((old, m.modified().ok()?, m.len())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    Some((false, std::time::UNIX_EPOCH, 0))
}

fn work(engine: Engine, inbox: changes::Inbox<Job>, ui: Weak<DeskWindow>, paused: Arc<AtomicBool>, whole: bool) {
    if let Some(names) = windows_lighting::in_the_way() {
        let held = LightId::ALL.into_iter().filter(|id| names.split(" and ").any(|n| n == id.name())).collect();
        tell(&ui, move |ui, editor| editor.held_by_windows(ui, held));
    }
    if whole && startup::installed() {
        tell(&ui, |ui, _| ui.global::<Desk>().set_has_sign_in(true));
    }
    let mut changes = changes::Folder::new(engine.home());
    let mut quick = false;
    let (mut shown, mut edits, mut mouse_known, mut menu) = (None, 0, false, vec![]);
    loop {
        if whole && !quick && !paused.load(Ordering::Relaxed) {
            let mouse = only_looking(|| engine.mouse());
            // Its memory only changes from here, so it's read once each time it's plugged in.
            let memory = (mouse.is_ok() && !mouse_known).then(|| only_looking(|| engine.mouse_choices()));
            mouse_known = mouse.is_ok() && memory.as_ref().is_none_or(Result::is_ok);
            tell(&ui, move |ui, editor| editor.mouse_read(ui, mouse, memory));
        }
        let stamp = settings_stamp(engine.home());
        let settings = engine.settings();
        let retry = settings.is_err();
        if shown.as_ref() != Some(&settings) {
            if PRIVATE_BUILD && whole && let Ok(s) = &settings {
                let lines = taskbar::lines(&s.looks);
                if lines != menu {
                    if let Err(e) = taskbar::write(engine.home(), &lines) {
                        engine.log().line(&format!("FAILED {e}"));
                    }
                    menu = lines;
                }
            }
            let tray_goes_by = |s: &Result<Settings>| s.as_ref().map(|s| (s.search, s.space_preview, s.mic, s.red_listening, s.theme.clone())).ok();
            if whole && shown.as_ref().is_some_and(|was| tray_goes_by(was) != tray_goes_by(&settings)) {
                tray::ask("settings");
            }
            shown = Some(settings.clone());
            tell(&ui, move |ui, editor| editor.settings_read(ui, settings, edits));
        }
        // The tray and the page share saved looks, even when the other one has focus.
        let interval = if quick { Duration::from_millis(500) } else { Duration::from_secs(3) };
        // The mouse still needs live readings on Lights. Otherwise a file
        // change or an explicit job is the only reason to wake up.
        let mouse = whole && !quick && !paused.load(Ordering::Relaxed);
        let changed = || stamp.is_none() || settings_stamp(engine.home()) != stamp;
        let first = match inbox.wait(&mut changes, (mouse || retry).then_some(interval), interval, changed) {
            Ok(job) => job,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        for job in std::iter::once(first).chain(inbox.0.try_iter()) {
            match job {
                Job::Stop => return,
                Job::QuickVisible(on) => quick = on,
                Job::LookAtMouse => {} // the loop does that next
                Job::Store(was, now) => store(&engine, &ui, false, |e| e.store_choices(&was, &now)),
                Job::PutBack(copy) => store(&engine, &ui, true, |e| e.store_memory(&e.plan_restore(Some(&copy))?.1)),
                job => {
                    edits += matches!(job, Job::Edit(..) | Job::Settled(..)) as u64;
                    if let Some((text, bad)) = run(&engine, job) {
                        tell(&ui, move |ui, _| message(ui, &text, bad));
                    }
                }
            }
        }
    }
}

fn store(engine: &Engine, ui: &Weak<DeskWindow>, put_back: bool, how: impl FnOnce(&Engine) -> Result<desk_control::engine::Stored>) {
    let done = how(engine);
    if let Ok(s) = &done {
        let _ = engine.remember_mouse(s.dpi, s.rate);
    }
    let memory = only_looking(|| engine.mouse_choices()).ok();
    tell(ui, move |ui, editor| editor.mouse_stored(ui, put_back, done, memory));
}

/// Do one job. Returns what to say about it, if anything.
fn run(engine: &Engine, job: Job) -> Option<(String, bool)> {
    let said = match job {
        Job::Settled(id, light, result) => {
            engine.note(id.name(), match &result {
                Ok(d) => {
                    let ms = |d: Duration| d.as_secs_f32() * 1000.0;
                    let checked = if d.checked { "read back the same" } else { "sent (the board never confirms)" };
                    let n = d.sends;
                    let how = format!("{n} sent, {:.0} ms typical, {:.0} ms worst", ms(d.typical), ms(d.worst));
                    Outcome::Done(format!("{light}, {checked} ({how})"))
                }
                Err(e) => Outcome::Failed(e.to_string()),
            });
            if id == LightId::Ram { return None; } // already saved by the worker under the lock
            engine.settled(id, &light, &result).map(|_| None)
        }
        Job::Edit(edit, note) => engine.edit_settings(edit).map(|_| {
            if let Some(note) = note {
                engine.log().line(&format!("ok {note}"));
            }
            None
        }),
        Job::WindowsLightingOff => windows_lighting::turn_off().map(|_| {
            engine.log().line("ok Windows Dynamic Lighting turned off, from the button");
            None
        }),
        Job::Stop | Job::LookAtMouse | Job::QuickVisible(_) | Job::Store(..) | Job::PutBack(_) => return None,
    };
    said.unwrap_or_else(|e| Some((capital(&e.to_string()), true)))
}

// ---- the window ----

thread_local! {
    static EDITOR: RefCell<Option<Rc<Editor>>> = const { RefCell::new(None) };
}

// Decision (28 December 2026): pages stay open. Only the same launcher can
// toggle its popup. Back peels off one layer and remembers where focus belongs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layer<'a> {
    Page(i32),
    Setup(&'a str),
    Looks,
    Outputs,
    Chats,
    Mic,
    More,
    Tray,
}
#[derive(Debug, PartialEq, Eq)]
enum Move<'a> {
    Open(Layer<'a>),
    Focus,
    Return(Layer<'a>),
}
fn route<'a>(current: Layer<'a>, request: Option<Layer<'a>>) -> Move<'a> {
    match request {
        Some(next) if next != current => Move::Open(next),
        Some(Layer::Page(_)) => Move::Focus,
        _ => Move::Return(current),
    }
}

#[test]
fn only_the_same_launcher_toggles_and_back_returns_one_layer() {
    use Layer::*;
    for page in [0, 1, 2, 3, 4, QUICK] {
        assert_eq!(route(Page(page), Some(Page(page))), Move::Focus);
        assert_eq!(route(Setup("list"), Some(Page(page))), Move::Open(Page(page)));
    }
    for from in ["list", "gear", "lights", "search"] {
        assert_eq!(route(Setup(from), Some(Setup(from))), Move::Return(Setup(from)));
        assert_eq!(route(Setup(from), None), Move::Return(Setup(from)));
        for other in ["list", "gear", "lights", "search"] {
            if other != from { assert_eq!(route(Setup(from), Some(Setup(other))), Move::Open(Setup(other))); }
        }
    }
    for layer in [Outputs, Chats, Looks, Mic, More, Tray] { assert_eq!(route(layer, None), Move::Return(layer)); }
}

/// What's on top, and Esc closes.
fn on_top<'a>(ui: &DeskWindow, launcher: &'a str) -> Layer<'a> {
    let d = ui.global::<Desk>();
    if d.get_panel() == "setup" { Layer::Setup(launcher) }
        else if d.get_panel() == "looks" { Layer::Looks }
        else if ui.global::<Volume>().get_choosing() { Layer::Outputs }
        else if ui.global::<Waiting>().get_choosing() { Layer::Chats }
        else if d.get_panel_only() && d.get_panel_more() { Layer::More }
        else if d.get_panel_only() && d.get_mic() && ui.global::<Mic>().get_expanded() { Layer::Mic }
        else if d.get_panel_only() { Layer::Tray }
        else { Layer::Page(d.get_top()) }
}

fn navigate(ui: &DeskWindow, request: Option<Layer<'_>>) -> bool {
    let d = ui.global::<Desk>();
    let volume = ui.global::<Volume>();
    let mic = ui.global::<Mic>();
    let launcher = d.get_launcher();
    let current = on_top(ui, launcher.as_str());
    match route(current, request) {
        Move::Open(Layer::Setup(from)) => {
            if volume.get_choosing() { volume.invoke_close(); }
            #[cfg(feature = "jobs")]
            if ui.global::<Waiting>().get_choosing() { ui.global::<Waiting>().invoke_close(); }
            d.set_launcher(from.into());
            d.set_setup_tab(if matches!(from, "gear" | "search") { 2 } else { 0 });
            d.set_panel("setup".into());
        }
        Move::Return(Layer::Setup(from)) => {
            d.set_panel("".into());
            match from {
                "gear" => d.set_focus_gear(d.get_focus_gear().wrapping_add(1)),
                "lights" => d.set_focus_lights(d.get_focus_lights().wrapping_add(1)),
                _ => d.set_focus_list(d.get_focus_list().wrapping_add(1)),
            }
        }
        Move::Return(Layer::Looks) => {
            d.set_panel("".into());
            d.set_focus_looks(d.get_focus_looks().wrapping_add(1));
        }
        Move::Return(Layer::Outputs) => { volume.set_by_keys(true); volume.invoke_close(); }
        #[cfg(feature = "jobs")]
        Move::Return(Layer::Chats) => ui.global::<Waiting>().invoke_close(),
        Move::Return(Layer::More) => d.set_panel_more(false),
        Move::Return(Layer::Mic) => mic.set_expanded(false),
        Move::Return(Layer::Tray) => d.invoke_panel_done("".into()),
        Move::Return(Layer::Page(QUICK)) => {
            d.set_launcher("quick".into());
            d.set_focus_list(d.get_focus_list().wrapping_add(1));
        }
        Move::Focus => ui.invoke_regain(),
        _ => return false,
    }
    true
}

fn connect(ui: &DeskWindow, editor: &Rc<Editor>) {
    let desk = ui.global::<Desk>();
    /// Hand a callback the window, the editor, and the live globals.
    macro_rules! on {
        ($set:ident, |$w:ident, $e:ident, $d:ident $(, $arg:ident)*| $body:expr) => {{
            let editor = editor.clone();
            desk.$set(move |$($arg),*| {
                let Some(ui) = editor.ui.upgrade() else { return };
                let ($w, $e, $d) = (&ui, &editor, &ui.global::<Desk>());
                let _ = $d;
                $body
            });
        }};
    }
    let weak = ui.as_weak();
    desk.on_back(move || weak.upgrade().is_some_and(|ui| navigate(&ui, None)));
    on!(on_settings_from, |w, _e, _d, from| { navigate(w, Some(Layer::Setup(from.as_str()))); });
    on!(on_select, |w, e, d, n| {
        if n != 4 && d.get_mouse_test() { e.mouse_test(w, false); }
        d.set_panel("".into());
        d.set_recording(false);
        d.set_naming(-1);
        d.set_slot(0);
        d.set_selected(n);
        e.show(w)
    });
    on!(on_unblock, |w, e, _d| { decided(w); e.unblock(w) });
    on!(on_undo, |w, e, _d| { decided(w); e.undo(w) });
    on!(on_held, |_w, e, _d| e.take_hold());
    on!(on_let_go, |w, e, _d, what| e.let_go(w, &what));

    on!(on_paint_at, |w, e, _d, x, y| e.paint_at(w, x, y));
    on!(on_paint_key, |w, e, _d, key| e.paint_key(w, key));
    on!(on_paint_group, |w, e, _d, name| e.paint_group(w, &name));
    on!(on_power, |w, e, _d| e.power(w));
    on!(on_effect_picked, |w, e, _d, name| e.effect_picked(w, &name));
    on!(on_count_picked, |w, e, _d, n| e.count_picked(w, n));
    on!(on_slot_picked, |w, e, d, n| {
        d.set_slot(n);
        e.show(w)
    });
    on!(on_colour_picked, |w, e, _d, hue, sat| e.colour_moved(w, hue, sat));
    on!(on_colour_used, |w, e, _d, hex| e.colour_used(w, &hex));
    on!(on_hex_entered, |w, e, _d, text| e.hex_entered(w, &text));
    on!(on_keep, |w, e, _d| { decided(w); e.keep(w) });
    on!(on_brightness_moved, |w, e, _d, place| e.brightness_moved(w, place));
    on!(on_speed_picked, |w, e, _d, n| e.speed_picked(w, n));
    on!(on_direction_picked, |w, e, _d, n| e.direction_picked(w, n));

    on!(on_look_use, |w, e, _d, name| e.use_look(w, &name));
    on!(on_look_save, |w, e, _d| { decided(w); e.save_look(w) });
    on!(on_look_rename, |w, e, _d, old, new| e.rename_look(w, &old, &new));
    on!(on_look_copy, |w, e, _d, name| e.copy_look(w, &name));
    on!(on_look_forget, |w, e, _d, name| { decided(w); e.forget_look(w, &name) });
    on!(on_look_export, |_w, e, _d, name| if let Some(look) = e.look_file(&name) {
        let ui = e.ui.clone();
        files::ask(Some(&name), move |path| {
            let text = serde_json::to_string_pretty(&look).expect("plain data") + "\n";
            if let Err(why) = std::fs::write(&path, text) {
                tell(&ui, move |ui, _| message(ui, &format!("Couldn’t export this look. {why}"), true));
            }
        })
    });
    on!(on_look_import, |_w, e, _d| {
        let ui = e.ui.clone();
        files::ask(None, move |path| {
            let read = std::fs::read_to_string(&path).map_err(|e| e.to_string());
            let look = read.and_then(|t| serde_json::from_str::<LookFile>(&t).map_err(|e| e.to_string()));
            tell(&ui, move |ui, editor| match look {
                Ok(look) => editor.import(ui, look),
                Err(why) => message(ui, &format!("Couldn’t import this look. {why}"), true),
            });
        })
    });

    on!(on_match_picked, |w, e, d, n| {
        d.set_match_light(n);
        e.show(w)
    });
    on!(on_tune_moved, |w, e, _d, which, place| e.tune_moved(w, which, place));
    on!(on_tune_reset, |w, e, _d| { decided(w); e.tune_reset(w) });
    on!(on_order_picked, |w, e, _d, header, n| e.order_picked(w, header as usize, Order::ALL[n as usize]));
    on!(on_try_colour, |w, e, _d, hex| e.try_colour(w, &hex));
    on!(on_flip, |w, e, d, which| {
        // With the icon gone, nothing here could unmute them.
        if which == "mic" && d.get_mic() && mic_screens::left_muted(&settings::find_home()) {
            message(w, "Your microphones are muted. Unmute them first, and then switch this off.", false);
        } else {
            e.flip(w, &which);
            if which == "search" {
                show_search_words(w, Duration::from_millis(600));
            }
        }
    });
    desk.on_show_icon(files::open_taskbar_settings);
    let weak = ui.as_weak();
    let taps = ui.global::<Taps>();
    taps.on_decided(move || if let Some(ui) = weak.upgrade() { decided(&ui) });
    taps.on_let_go_early(desk_search::stage::let_go_early);
    on!(on_ask_tray, |w, _e, _d, what| {
        if what == "forget" { decided(w); }
        ask_tray(w, &what);
    });
    on!(on_drag, |w, _e, _d| panel::drag(w));
    // Traverse Slint's own focus order, including disabled and folded rows
    // being skipped. These are local toolkit events, never system keystrokes.
    on!(on_panel_step, |w, _e, _d, back| {
        use slint::platform::{Key, WindowEvent};
        let text: slint::SharedString = if back { Key::Backtab } else { Key::Tab }.into();
        w.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        w.window().dispatch_event(WindowEvent::KeyReleased { text });
    });
    on!(on_panel_done, |w, _e, _d, what| {
        if !what.is_empty() {
            // It takes a moment to start, and the panel goes by itself once something else opens.
            if tray::running().is_none() && what != "quit" { return ask_tray(w, &what); }
            tray::ask(&what);
        } else {
            tray::panel_put_away(single::asked_at());
        }
        panel::put_away(w);
    });

    on!(on_part_picked, |w, e, _d, part| e.part_picked(w, part));
    on!(on_job_picked, |w, e, _d, words| e.job_picked(w, &words));
    on!(on_key_heard, |w, e, _d, text, ctrl, shift, alt| e.key_heard(w, &text, [ctrl, shift, alt]));
    on!(on_keys_used, |w, e, _d| {
        decided(w);
        e.keys_used(w);
        w.invoke_regain()
    });
    on!(on_level_picked, |w, e, d, n| {
        d.set_level(n);
        e.show(w)
    });
    on!(on_level_moved, |w, e, _d, place| {
        e.level_moved(w, place);
        e.show(w)
    });
    on!(on_level_typed, |w, e, _d, text| e.level_typed(w, &text));
    on!(on_start_here, |w, e, _d| e.start_here(w));
    on!(on_shift_here, |w, e, _d| e.shift_here(w));
    on!(on_rate_picked, |w, e, _d, n| e.rate_picked(w, n));
    on!(on_mouse_save, |w, e, _d| { decided(w); e.mouse_save(w) });
    on!(on_mouse_put_back, |w, e, _d| { decided(w); e.mouse_put_back(w) });
    on!(on_mouse_test_run, |w, e, _d, on| e.mouse_test(w, on));
    on!(on_mouse_test_retry, |w, e, _d| e.mouse_test_retry(w));
    on!(on_mouse_test_pointer, |w, e, _d, action| e.mouse_test_pointer(w, &action));

    // Pictures are made at the screen's real size, so they're never stretched.
    let pixels = {
        let ui = ui.as_weak();
        move |v: f32| (v * ui.upgrade().map_or(1.0, |ui| ui.window().scale_factor())).round().max(1.0) as usize
    };
    let (size, painter) = (pixels.clone(), editor.clone());
    desk.on_picture(move |w, h, wide, _version| painter.paint(size(w), size(h), wide));
    let (size, painter) = (pixels.clone(), editor.clone());
    desk.on_keys_picture(move |w, h, wide, _version| painter.paint_close(size(w), size(h), wide));
    #[cfg(feature = "jobs")]
    {
        let (size, painter) = (pixels.clone(), editor.clone());
        desk.on_flat_picture(move |w, h, wide, _version| painter.paint_flat(size(w), size(h), wide));
        let (size, painter) = (pixels.clone(), editor.clone());
        desk.on_flat_glass(move |edge, w| painter.paint_glass(edge, size(w)));
    }
    desk.on_key_box(|at| {
        let all = desk_control::keys::keys();
        let k = &all[(at.max(0) as usize).min(all.len() - 1)];
        crate::KeyBox { name: k.name.into(), x: k.x, y: k.y, w: k.w, h: k.h }
    });
    desk.on_key_beside(|at, right, down| desk_control::keys::beside(at.max(0) as usize, right, down) as i32);
    let (size, painter) = (pixels.clone(), editor.clone());
    desk.on_mouse_picture(move |w| painter.paint_mouse(size(w)));

    // The Theme page.
    let theme = ui.global::<Theme>();
    let (size, painter) = (pixels.clone(), editor.clone());
    theme.on_mark(move |card, tool, w, _version| painter.theme_mark(card, tool, size(w)));
    macro_rules! themed {
        ($set:ident, |$w:ident, $e:ident $(, $arg:ident)*| $body:expr) => {{
            let editor = editor.clone();
            theme.$set(move |$($arg),*| {
                let Some(ui) = editor.ui.upgrade() else { return };
                let ($w, $e) = (&ui, &editor);
                $body
            });
        }};
    }
    themed!(on_picked, |w, e, card| e.theme_picked(w, card));
    themed!(on_colour_picked, |w, e, which, colour| e.theme_colour(w, which, colour));
    themed!(on_hex_entered, |w, e, which, text| e.theme_hex(w, which, &text));
    themed!(on_held, |_w, e, which| e.theme_held(which));
    themed!(on_moved, |w, e, which, hue, sat| e.theme_moved(w, which, hue, sat));
    themed!(on_let_go, |w, e| e.theme_let_go(w));
    themed!(on_mode_picked, |w, e, n| e.theme_mode(w, n));
    themed!(on_text_picked, |w, e, n| e.theme_text(w, n));
    themed!(on_lights_flipped, |w, e| e.theme_lights(w));
}

/// The part by the clock opens the search, the clipboard history, and the rest. When it isn't there, it's started first, so
/// a click does what it says instead of telling him about a part he never sees.
fn ask_tray(ui: &DeskWindow, what: &str) {
    if tray::running().is_some() { return tray::ask(what); }
    let requested = clock_ms();
    let started = std::env::current_exe().and_then(|exe| {
        use std::os::windows::process::CommandExt;
        std::process::Command::new(exe).arg("--tray").creation_flags(0x0800_0000)
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn()
    });
    match started {
        Ok(child) => once_there(ui.as_weak(), what.into(), 50, child, requested),
        Err(e) => {
            Engine::new(None).log().line(&format!("FAILED tray launch requested={requested}: {e}"));
            message(ui, "Rocker couldn’t open that. Close Rocker and open it again.", true);
        }
    }
}

/// Up to five seconds, a tenth at a time, without holding the window up.
fn once_there(ui: slint::Weak<DeskWindow>, what: String, left: u32, mut child: std::process::Child, requested: u128) {
    slint::Timer::single_shot(Duration::from_millis(100), move || {
        if tray::running().is_some() { return tray::ask(&what); }
        if left > 0 { return once_there(ui, what, left - 1, child, requested); }
        let status = child.try_wait();
        Engine::new(None).log().line(&format!("FAILED tray not ready requested={requested} pid={} status={status:?}", child.id()));
        if let Some(ui) = ui.upgrade() { message(&ui, "Rocker couldn’t open that. Close Rocker and open it again.", true); }
    });
}

/// Something was just deleted, ended, or confirmed, so the next tap waits until he could have seen it.
fn decided(ui: &DeskWindow) {
    desk_search::stage::decided(ui.global::<Wide>().get_on());
}

fn message(ui: &DeskWindow, text: &str, bad: bool) {
    let desk = ui.global::<Desk>();
    desk.set_light_message(false);
    desk.set_message(text.into());
    desk.set_message_bad(bad);
    if text.is_empty() || bad {
        return;
    }
    // Something that only explains goes away once there's been time to read it.
    let (window, text) = (ui.as_weak(), desk.get_message());
    slint::Timer::single_shot(Duration::from_secs(6), move || {
        if let Some(ui) = window.upgrade()
            && ui.global::<Desk>().get_message() == text
        {
            ui.global::<Desk>().set_message("".into());
        }
    });
}

/// Turn the stand-ins on for this whole test program. A test that asks about them calls this first,
/// because the first question settles it.
#[cfg(test)]
pub(crate) fn stand_ins() -> std::path::PathBuf {
    let folder = std::env::temp_dir().join(format!("rocker-page-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    desk_control::fake::start(&folder);
    desk_control::fake::folder().unwrap()
}
