//! Desk Control. What stays running is the tray icon, in tray.rs. The window is a process of its own that
//! lasts as long as the window does, so a closed window leaves nothing behind in memory.
//!
//! The window's look and layout are in ui/; this file joins them to the engine. Each light has a thread of its own, and one more does everything slower, so the window never waits.
#![windows_subsystem = "windows"]

mod app_icon;
mod background_priority;
mod editor;
mod files;
mod frame;
mod helpers;
mod launchers;
mod mouse_tab;
mod panel;
// Files called private-* never go in the public copy. See public/export.ps1.
#[cfg(all(feature = "jobs", not(feature = "try")))]
#[path = "private-panel-t3.rs"]
mod panel_t3;
mod pc_paint;
#[allow(dead_code)]
mod priority_process;
mod priority_rules;
mod rows;
mod scene;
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

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread;
use std::time::Duration;

use desk_control::PRIVATE_BUILD;
use desk_control::aura::Order;
use desk_control::engine::{Engine, Outcome};
use desk_control::error::{Error, Result};
use desk_control::live::{Done, Event, Live};
use desk_control::look::{Light, LightId, LookFile};
use desk_control::onboard::Choices;
use desk_control::settings::{self, Settings};
use desk_control::takeover::{self, Takeover};
use desk_mic::screens::{self as mic_screens, Row};
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{ComponentHandle, Weak};

use editor::{Editor, LightView};
use rows::{capital, model};
use this_pc::ThisPc;

slint::include_modules!();

/// Slower work that the window doesn't wait for. Colours don't go through here; they go straight to
/// each light's own thread.
enum Job {
    /// Look at the mouse now.
    LookAtMouse,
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

fn main() {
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
        Some("--window") => window(None, match std::env::args().nth(2).as_deref() {
            Some("pc") => 1,
            Some("jobs") if PRIVATE_BUILD => tray::JOBS_TAB,
            Some("jobs") => wrong_use("--window jobs"),
            _ => 0,
        }),
        Some("--panel") => {
            let mut at = std::env::args().skip(2).map(|n| n.parse().unwrap_or(0));
            window(Some((at.next().unwrap_or(0), at.next().unwrap_or(0))), 0)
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
        Some("--scan") => std::process::exit(desk_tools::disk::run::command(&std::env::args().skip(2).collect::<Vec<_>>())),
        Some("--help" | "-h") if std::env::args().len() == 2 => println!("{USAGE}"),
        Some("--version") if std::env::args().len() == 2 => println!("Rocker {}", env!("CARGO_PKG_VERSION")),
        #[cfg(feature = "try")]
        Some("--try") => {
            let [what, to] = [2, 3].map(|n| std::env::args().nth(n).unwrap_or_default());
            assert!(desk_control::fake::folder().is_some(), "only on stand-in lights");
            try_it::begin(&what, std::path::Path::new(&to));
            window((what == "panel").then_some((1200, 900)), 0)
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
}

/// Every way this program is started, by a person, by Windows, by `install.ps1`, or by itself.
#[cfg(not(feature = "jobs"))]
const USAGE: &str = "Rocker.exe                     open the window, on Running now
Rocker.exe --open <tool>       open one tool: pc, disk, apps, search, clipboard, volume, or mic
Rocker.exe --tray              start by the clock, with no window
Rocker.exe --sign-in           start by the clock if enabled
Rocker.exe --quit              end the copy by the clock
Rocker.exe --check <tool>      see that one tool still works: pc, search, clipboard, mic, volume, disk, or apps
Rocker.exe --scan <folder>     add up a drive or folder (rocker-cli scan --help has the options)
Rocker.exe --set <file> [clips]  import settings (install.ps1)
Rocker.exe --mic-let-go        unmute every microphone it muted (install.ps1)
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
Rocker.exe --no-taskbar-menu   take its menu off the taskbar (install.ps1)
Rocker.exe --thumbnail <file> <size>  draw one file's picture and write it out (the search)
It ends with 0 when that worked, 1 when it failed, and 2 for a switch there isn't.";

/// Nothing opens and nothing changes. It says how it's started, to whoever gave it somewhere to say it, and ends with 2.
fn wrong_use(switch: &str) -> ! {
    eprintln!("Rocker has no {switch}. Nothing was opened or changed.\n{USAGE}");
    std::process::exit(2)
}

/// A new PC has no saved scans, and that's not a fault.
fn no_scans() -> bool {
    Engine::new(None).settings().is_ok_and(|s| s.disk_scans.is_none())
}

/// Whether one tool still works on this PC: 0 when it does, 1 when something it needs is missing, and 2 for a tool there
/// isn't. It says what it found, for whoever started it with somewhere to read that. No window, no lights, and nothing saved.
fn check(tool: &str) -> i32 {
    // The search reads every name there is, which can take a while on a busy PC.
    let most = if tool == "search" { 120 } else { 20 };
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(most));
        println!("FAILED  it took more than {most} seconds");
        std::process::exit(1);
    });
    // Each tool has a line here, with a list of what it looked at.
    let looked = match tool {
        "pc" => desk_control::pc::check::all(),
        "volume" => desk_tools::sound::check(),
        "disk" if no_scans() => {
            println!("not set up: settings.json names no folder of saved scans, as disk_scans");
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
        "disk" => desk_tools::disk::check(&Engine::new(None).settings().ok().and_then(|s| s.disk_scans).unwrap_or_default()),
        "apps" => desk_tools::apps::check(),
        "clipboard" => desk_clipboard::check::all(),
        // It reads who has one open, and never opens one.
        "mic" => desk_mic::check(),
        // It has an answer of its own, 75, for a PC that was too busy to time it on.
        "search" => {
            #[cfg(not(feature = "released"))]
            if let Some(folder) = desk_control::fake::folder() {
                return helpers::search_fixture::check(folder);
            }
            let config = desk_search::Config::standard(Engine::new(None).home());
            return desk_search::check::run(&config, |line| println!("{line}")).code() as i32;
        }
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

/// Say which shortcut opens the search. After its switch is pressed, the tray needs a moment to take one.
fn show_search_words(ui: &DeskWindow, after: Duration) {
    // try_it.rs has no tray to ask, and sets the words itself.
    if cfg!(feature = "try") {
        return;
    }
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    let ui = ui.as_weak();
    slint::Timer::single_shot(after, move || {
        let mine = ASKED.fetch_add(1, Ordering::Relaxed) + 1;
        // A busy tray takes its time to answer, so the window doesn't wait for it. With no answer, no shortcut is named.
        thread::spawn(move || {
            let words = tray::search_words().unwrap_or_default();
            let _ = ui.upgrade_in_event_loop(move |ui| {
                // A slow answer never replaces a newer one.
                if ASKED.load(Ordering::Relaxed) == mine {
                    ui.global::<Desk>().set_search_words(words.into());
                }
            });
        });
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

// Also covers requests from an existing tray or a registered window message.
fn tab_for_build(tab: i32) -> i32 {
    if PRIVATE_BUILD || matches!(tab, 1..=3) { tab } else { 1 }
}

#[cfg(all(test, not(feature = "jobs")))]
#[test]
fn public_navigation_defaults_to_this_pc_and_rejects_private_tabs() {
    for tab in [-1, 0, 4, tray::JOBS_TAB, i32::MAX] {
        assert_eq!(tab_for_build(tab), 1);
    }
    for tab in 1..=3 {
        assert_eq!(tab_for_build(tab), tab);
    }
}

/// The window, or the small panel over the tray icon at `panel`. They're one program with one set of lights
/// behind it, so a switch or a slider does exactly the same thing in both.
fn window(panel: Option<(i32, i32)>, first_tab: i32) {
    let first_tab = tab_for_build(first_tab);
    let on_pc = matches!(first_tab, 1 | tray::JOBS_TAB);
    let Some(_only) = single::claim(if panel.is_some() { "panel" } else { "window" }) else {
        if panel.is_none() && on_pc {
            single::ask_for_tab(first_tab);
        }
        return;
    };
    let engine = Engine::new(None);
    let settings = engine.settings();
    rocker_theme::set(&settings.as_ref().map(|s| s.theme.clone()).unwrap_or_default());
    let page = panel.is_none().then(|| {
        let known = settings.as_ref().ok();
        #[cfg(feature = "jobs")]
        let jobs = known.map(|s| s.jobs_command.clone()).unwrap_or_default();
        #[cfg(not(feature = "jobs"))]
        let jobs = Vec::new();
        let watch = known.filter(|_| PRIVATE_BUILD).and_then(|s| s.watch_file.clone());
        ThisPc::start(engine.home().to_path_buf(), watch, jobs, on_pc)
    });
    let ui = match panel::dress(panel.is_some()).and_then(|_| DeskWindow::new()) {
        Ok(ui) => ui,
        Err(e) => {
            engine.log().line(&format!("FAILED window: {e}"));
            std::process::exit(1);
        }
    };
    panel::follow_theme(&ui, panel.is_some());
    let known = settings.clone().unwrap_or_default();
    #[cfg(feature = "jobs")]
    ui.global::<Pc>().set_has_jobs(!known.jobs_command.is_empty());
    let (known_share, mic) = (known.list_share, known.mic);
    let home = engine.home().to_path_buf();
    let scans = known.disk_scans.clone().unwrap_or_default();
    // What the tools log goes in the same file as the rest.
    let log: desk_tools::Log = {
        let file = desk_control::log::Log::new(&home);
        Arc::new(move |line| file.line(line))
    };
    let (jobs, inbox) = channel();
    let live = {
        let (ui, jobs) = (ui.as_weak(), jobs.clone());
        Live::for_window(LightId::ALL.map(|id| (known.last.get(id).cloned(), known.setup(id))), move |event| {
            if let Event::Settled { id, light, result } = &event {
                let _ = jobs.send(Job::Settled(*id, light.clone(), result.clone()));
            }
            tell(&ui, move |ui, editor| editor.heard(ui, event));
        })
    };
    let editor = Rc::new(Editor::new(ui.as_weak(), live, jobs, known));
    EDITOR.with(|e| *e.borrow_mut() = Some(editor.clone()));
    let desk = ui.global::<Desk>();
    desk.set_private_build(PRIVATE_BUILD);
    desk.set_order_names(model(Order::ALL.iter().map(|o| o.name().into()).collect()));
    connect(&ui, &editor);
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
    if let Some(page) = &page {
        if !cfg!(feature = "try") {
            panel::first_size(&ui);
        }
        desk.set_top(on_pc as i32);
        let (window, pc, tools, theme) = (ui.as_weak(), page.clone(), pages.clone(), editor.clone());
        desk.on_top_picked(move |n| {
            let Some(ui) = window.upgrade() else { return };
            if ui.global::<Desk>().get_mouse_test() { theme.mouse_test(&ui, false); }
            let n = tab_for_build(n);
            let jobs = n == tray::JOBS_TAB;
            let n = if jobs { 1 } else { n };
            ui.global::<Desk>().set_top(n);
            if n == 4 {
                theme.theme_opened(&ui);
            }
            pc.seen(n == 1 && !ui.window().is_minimized());
            if jobs {
                pc.show_jobs();
            }
            tools.iter().for_each(|t| t.seen(n, true));
            ui.invoke_regain();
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
        let mut keys = slint::winit_030::winit::keyboard::ModifiersState::empty();
        // Before the first picture, so Windows' own bar never shows.
        ui.window().on_winit_window_event(move |_, event| {
            let Some(ui) = window.upgrade() else { return EventResult::Propagate };
            if let Some(w) = single::ours() && !ui.global::<Desk>().get_own_title() {
                frame::attach(&ui, w);
            }
            use slint::winit_030::winit::event::WindowEvent;
            if let WindowEvent::ModifiersChanged(modifiers) = event { keys = modifiers.state(); }
            if matches!(event, WindowEvent::Focused(false)) { keys = Default::default(); }
            if matches!(event, WindowEvent::Moved(_) | WindowEvent::ScaleFactorChanged { .. }) { panel::keep_to_screen(&ui); }
            if mouse.mouse_test_event(&ui, event, keys) { return EventResult::PreventDefault; }
            EventResult::Propagate
        });
    }
    if PRIVATE_BUILD { connect_takeover(&ui); }
    let window = ui.as_weak();
    desk.on_windows_own(move || {
        if let (Err(e), Some(ui)) = (takeover::open_windows_own(""), window.upgrade()) {
            message(&ui, &capital(&e.to_string()), true);
        }
    });
    let window = ui.as_weak();
    desk.on_windows_startup(move || {
        if let (Err(e), Some(ui)) = (desk_control::pc::act::open(WINDOWS_STARTUP, "", None, false), window.upgrade()) {
            message(&ui, &capital(&e.to_string()), true);
        }
    });
    editor.settings_read(&ui, settings, 0);
    editor.show(&ui);
    // Both are kept for as long as the panel is open.
    let _mic = (panel.is_some() && mic).then(|| mic_row(&ui, log.clone(), &home));
    let _sound = panel.map(|at| {
        desk.set_dock_available(tray::dock_available());
        desk.set_dock_enabled(tray::dock_enabled(&home));
        desk.set_search_words(std::env::args().nth(4).unwrap_or_default().into());
        panel::close_when_left(&ui);
        // try_it.rs fills it with its own.
        #[cfg(all(feature = "jobs", not(feature = "try")))]
        {
            let log = log.clone();
            panel_t3::start(&ui, move |line| log(line));
        }
        let room = panel::room(&ui, at);
        tools::panel(&ui, log, !desk_control::fake::on(), move |ui| panel::measure(ui, room), move |ui| panel::place(ui, at))
    });

    let paused = Arc::new(AtomicBool::new(false));
    let worker = {
        let (ui, paused) = (ui.as_weak(), paused.clone());
        thread::spawn(move || work(engine, inbox, ui, paused, panel.is_none()))
    };
    if panel.is_none() {
        show_search_words(&ui, Duration::from_millis(400));
    }
    // No reading from the devices while nobody can see the window.
    let watch = slint::Timer::default();
    let (window, pause, pc, tools) = (ui.as_weak(), editor.clone(), page.clone(), pages.clone());
    let mut marked = panel.is_some(); // a second start only brings up the window
    watch.start(slint::TimerMode::Repeated, Duration::from_millis(250), move || {
        marked = marked || single::mark();
        if let Some(ui) = window.upgrade() {
            let (minimised, top) = (ui.window().is_minimized(), ui.global::<Desk>().get_top());
            let on_pc = top == 1;
            let away = minimised || top != 0;
            if paused.swap(away, Ordering::Relaxed) != away {
                pause.live.pause(away);
            }
            if let Some(pc) = &pc {
                pc.seen(on_pc && !minimised);
            }
            tools.iter().for_each(|t| t.seen(top, single::in_front()));
            pause.follow_windows(&ui);
        }
    });
    if let (true, Some(page)) = (on_pc, &page) {
        page.first(&ui);
    }
    // The panel shows itself, once it knows how tall it is.
    let _ = if panel.is_some() { slint::run_event_loop() } else { ui.run() };
    page.iter().for_each(|p| p.finish());
    // Send and check what's still waiting, then let the other thread write it down and end.
    editor.live.finish();
    editor.send(Job::Stop);
    let _ = worker.join();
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

/// The panel's line for the microphones. It only reads. The tray program does the muting, because it's still there when the
/// panel has closed.
fn mic_row(ui: &DeskWindow, log: desk_mic::Log, home: &std::path::Path) -> Row {
    let mic = ui.global::<Mic>();
    mic.set_muted(mic_screens::left_muted(home));
    mic.on_press(|| mic_screens::ask(mic_screens::Ask::Press));
    let ui = ui.as_weak();
    Row::start(log, home, move |words| {
        let _ = ui.upgrade_in_event_loop(move |ui| {
            let mic = ui.global::<Mic>();
            mic.set_muted(words.muted);
            mic.set_tone(mic_screens::panel::tone(words.tone));
            mic.set_head(words.head.into());
            mic.set_button(words.button.into());
        });
    })
}

/// Say something to the window from another thread.
fn tell(ui: &Weak<DeskWindow>, what: impl FnOnce(&DeskWindow, &Editor) + Send + 'static) {
    let _ = ui.upgrade_in_event_loop(move |ui| {
        if let Some(editor) = EDITOR.with(|e| e.borrow().clone()) {
            what(&ui, &editor);
        }
    });
}

fn work(engine: Engine, inbox: Receiver<Job>, ui: Weak<DeskWindow>, paused: Arc<AtomicBool>, whole: bool) {
    if PRIVATE_BUILD && let Some(names) = windows_lighting::in_the_way() {
        let held = LightId::ALL.into_iter().filter(|id| names.split(" and ").any(|n| n == id.name())).collect();
        tell(&ui, move |ui, editor| editor.held_by_windows(ui, held));
    }
    if whole && startup::installed() {
        tell(&ui, |ui, _| ui.global::<Desk>().set_has_sign_in(true));
    }
    let (mut shown, mut edits, mut mouse_known, mut menu) = (None, 0, false, vec![]);
    loop {
        if PRIVATE_BUILD && whole && !paused.load(Ordering::Relaxed) {
            let mouse = engine.mouse();
            // Its memory only changes from here, so it's read once each time it's plugged in.
            let memory = (mouse.is_ok() && !mouse_known).then(|| engine.mouse_choices());
            mouse_known = mouse.is_ok() && memory.as_ref().is_none_or(Result::is_ok);
            tell(&ui, move |ui, editor| editor.mouse_read(ui, mouse, memory));
        }
        // Only when the file changed, which the command line can do too.
        let settings = engine.settings();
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
            let tray_goes_by = |s: &Result<Settings>| s.as_ref().map(|s| (s.search, s.space_preview, s.mic, s.theme.clone())).ok();
            if whole && shown.as_ref().is_some_and(|was| tray_goes_by(was) != tray_goes_by(&settings)) {
                tray::ask("settings");
            }
            shown = Some(settings.clone());
            tell(&ui, move |ui, editor| editor.settings_read(ui, settings, edits));
        }
        let first = match inbox.recv_timeout(Duration::from_secs(3)) {
            Ok(job) => job,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        for job in std::iter::once(first).chain(inbox.try_iter()) {
            // Public windows and panels only persist ordinary settings.
            if !PRIVATE_BUILD && !matches!(job, Job::Edit(..) | Job::Stop) { continue; }
            match job {
                Job::Stop => return,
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
    let memory = engine.mouse_choices().ok();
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
            match result {
                Ok(_) => engine.ram_waits(id, false).and_then(|_| engine.remember(id, &light)).map(|_| None),
                Err(Error::Waiting(_)) => engine.ram_waits(id, true).and_then(|_| engine.remember(id, &light)).map(|_| None),
                Err(_) => return None, // the window says so itself
            }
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
        Job::Stop | Job::LookAtMouse | Job::Store(..) | Job::PutBack(_) => return None,
    };
    said.unwrap_or_else(|e| Some((capital(&e.to_string()), true)))
}

// ---- the window ----

thread_local! {
    static EDITOR: RefCell<Option<Rc<Editor>>> = const { RefCell::new(None) };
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
    on!(on_select, |w, e, d, n| {
        if n != 4 && d.get_mouse_test() { e.mouse_test(w, false); }
        d.set_panel("".into());
        d.set_recording(false);
        d.set_naming(-1);
        d.set_slot(0);
        d.set_selected(n);
        e.show(w)
    });
    on!(on_unblock, |w, e, _d| e.unblock(w));
    on!(on_undo, |w, e, _d| e.undo(w));
    on!(on_held, |_w, e, _d| e.take_hold());
    on!(on_let_go, |w, e, _d, what| e.let_go(w, &what));

    on!(on_paint_at, |w, e, _d, x, y| e.paint_at(w, x, y));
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
    on!(on_keep, |w, e, _d| e.keep(w));
    on!(on_brightness_moved, |w, e, _d, place| e.brightness_moved(w, place));
    on!(on_speed_picked, |w, e, _d, n| e.speed_picked(w, n));
    on!(on_direction_picked, |w, e, _d, n| e.direction_picked(w, n));

    on!(on_look_use, |w, e, _d, name| e.use_look(w, &name));
    on!(on_look_save, |w, e, _d| e.save_look(w));
    on!(on_look_rename, |w, e, _d, old, new| e.rename_look(w, &old, &new));
    on!(on_look_copy, |w, e, _d, name| e.copy_look(w, &name));
    on!(on_look_forget, |w, e, _d, name| e.forget_look(w, &name));
    on!(on_look_export, |_w, e, _d, name| if let Some(look) = e.look_file(&name) {
        let ui = e.ui.clone();
        files::ask(Some(&name), move |path| {
            let text = serde_json::to_string_pretty(&look).expect("plain data") + "\n";
            if let Err(why) = std::fs::write(&path, text) {
                tell(&ui, move |ui, _| message(ui, &format!("Couldn't save it: {why}"), true));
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
                Err(why) => message(ui, &format!("That file isn't a look from here: {why}"), true),
            });
        })
    });

    on!(on_match_picked, |w, e, d, n| {
        d.set_match_light(n);
        e.show(w)
    });
    on!(on_tune_moved, |w, e, _d, which, place| e.tune_moved(w, which, place));
    on!(on_tune_reset, |w, e, _d| e.tune_reset(w));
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
    on!(on_setup_opened, |w, _e, _d| show_search_words(w, Duration::ZERO));
    desk.on_show_icon(files::open_taskbar_settings);
    desk.on_ask_tray(|what| tray::ask(&what));
    on!(on_panel_done, |w, _e, _d, what| {
        tray::ask(&what);
        let _ = w.hide();
    });

    on!(on_part_picked, |w, e, _d, part| e.part_picked(w, part));
    on!(on_job_picked, |w, e, _d, words| e.job_picked(w, &words));
    on!(on_key_heard, |w, e, _d, text, ctrl, shift, alt| e.key_heard(w, &text, [ctrl, shift, alt]));
    on!(on_keys_used, |w, e, _d| {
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
    on!(on_mouse_save, |w, e, _d| e.mouse_save(w));
    on!(on_mouse_put_back, |w, e, _d| e.mouse_put_back(w));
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

fn message(ui: &DeskWindow, text: &str, bad: bool) {
    let desk = ui.global::<Desk>();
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
