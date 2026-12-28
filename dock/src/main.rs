//! `rocker-dock`: the dock as its own program. It opens no console, so nothing flashes when it starts.

#![windows_subsystem = "windows"]

use std::io::Write;
use std::process::ExitCode;

use rocker_dock::look::Theme;
use rocker_dock::model::TextSize;
use rocker_dock::run::{self, Options};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};

const HELP: &str = "\
rocker-dock: Rocker’s taskbar.

Only Rocker’s tray can switch between the two taskbars.

  rocker-dock                      started by Rocker’s tray
  rocker-dock --help               this text
  rocker-dock --version            its version
  rocker-dock --check              report which shell features this build can enable
  rocker-dock --check --json       the same report for scripts

Options:
  --theme NAME                     drum-machine, lit-switch, guitar-amp, stage-light, rocking-chair
  --light | --dark                 light or dark. Without either it follows Windows
  --text SIZE                      normal, large, largest
  --data FOLDER                    where Rocker keeps its pins (dock-pins.json) and its setting (dock.json).
                                   Without it, pins are read from Windows each start and kept nowhere
  --host PID:HWND                   Rocker's tray owner. Used when the tray starts Rocker’s taskbar
Exit codes: 0 fine, 1 it failed, 2 the command line wasn't understood.
";

#[cfg(not(feature = "released"))]
const FIXTURE_HELP: &str = "\nDESK_DOCK_FIXTURE options\n  --made-up N         show N made-up apps without reading real apps\n  --pictures FOLDER   save fixture pictures and exit\n";
#[cfg(feature = "released")]
const FIXTURE_HELP: &str = "";

/// Say something to whoever ran us. A program with no console has nowhere to print unless its output was sent
/// somewhere, so when it wasn't, borrow the console we were started from.
fn say(text: &str, error: bool) {
    // Safety: joins the parent's console if there is one. It fails harmlessly if output already goes to a pipe or file.
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
    let _ = if error { std::io::stderr().write_all(text.as_bytes()) } else { std::io::stdout().write_all(text.as_bytes()) };
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut o = Options::default();
    let mut all = args.iter();
    while let Some(a) = all.next() {
        let mut value = || all.next().ok_or(format!("{a} needs a value. Run rocker-dock --help"));
        match a.as_str() {
            "--theme" => {
                let v = value()?;
                o.theme = Theme::from_key(v).ok_or(format!("no theme called {v}. Run rocker-dock --help for the five names"))?;
            }
            "--light" => o.light = Some(true),
            "--dark" => o.light = Some(false),
            "--text" => {
                o.text = match value()?.as_str() {
                    "normal" => TextSize::Normal,
                    "large" => TextSize::Large,
                    "largest" => TextSize::Largest,
                    v => return Err(format!("no text size called {v}. It's normal, large, or largest")),
                }
            }
            #[cfg(not(feature = "released"))]
            "--made-up" => {
                let v = value()?;
                o.made_up = Some(v.parse::<usize>().ok().filter(|n| *n <= 512).ok_or("--made-up needs a number from 0 to 512")?);
            }
            #[cfg(not(feature = "released"))]
            "--pictures" => o.pictures = Some(value()?.into()),
            "--data" => o.data = Some(value()?.into()),
            "--host" => o.host = Some(rocker_dock::host::Host::parse(value()?).ok_or("--host needs PID:HWND")?),
            other => return Err(format!("{other} isn't something rocker-dock knows. Run rocker-dock --help")),
        }
    }
    Ok(o)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = rocker_dock::watcher::command(&args) { std::process::exit(code); }
    let json = args.iter().any(|a| a == "--json");
    let switches: Vec<_> = args.iter().filter(|a| a.as_str() != "--json").map(String::as_str).collect();
    if matches!(switches.as_slice(), ["--help"] | ["-h"]) {
        let help = [HELP, FIXTURE_HELP].concat();
        if json {
            say(&format!("{}\n", serde_json::json!({"help": help})), false);
            return ExitCode::SUCCESS;
        }
        say(&help, false);
        return ExitCode::SUCCESS;
    }
    if matches!(switches.as_slice(), ["--version"] | ["-V"]) {
        if json {
            say(concat!("{\"program\":\"rocker-dock\",\"version\":\"", env!("CARGO_PKG_VERSION"), "\"}\n"), false);
            return ExitCode::SUCCESS;
        }
        say(concat!("rocker-dock ", env!("CARGO_PKG_VERSION"), "\n"), false);
        return ExitCode::SUCCESS;
    }
    if switches == ["--check"] {
        if json {
            let live = cfg!(feature = "released");
            let info = serde_json::json!({"ok":true,"mode":if live { "tray-handover" } else { "fixture" },
                "can_hide_windows_taskbar":live, "can_replace_windows_key":false});
            say(&format!("{info}\n"), false);
        } else {
            say("Rocker’s tray can hand over the taskbar. Windows keeps the Windows key.\n", false);
        }
        return ExitCode::SUCCESS;
    }
    if json {
        say("{\"ok\":false,\"error\":\"--json requires --check, --version, or --help\"}\n", false);
        return ExitCode::from(2);
    }
    match parse(&args) {
        Ok(options) => {
            #[cfg(feature="released")]
            if !options.host.is_some_and(rocker_dock::watcher::real_tray) { say("Turn on Rocker’s taskbar in Quick controls.\n", true); return ExitCode::from(2); }
            ExitCode::from(run::run(options) as u8)
        },
        Err(why) => {
            say(&format!("{why}\n"), true);
            ExitCode::from(2)
        }
    }
}
