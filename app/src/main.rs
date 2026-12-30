//! rocker-cli: the command-line version of Rocker, installed beside it as `rocker-cli.exe`. Runs once and exits.

#[allow(dead_code)]
mod priority_process;
#[allow(dead_code)]
mod priority_rules;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use desk_control::engine::{Engine, Outcome, Stored};
use desk_control::error::{Error, Result, hex};
use desk_control::keys::{self, Painting};
use desk_control::look::{Colour, Direction, Effect, Light, LightId, Look, Speed, build_effect, check_percent};
use desk_control::memory::Plan;
use desk_control::mouse::Mode;
use desk_control::pc::{self, Reader, read};
use desk_control::onboard::{Action, BUTTONS, Change, button_number, differences};

mod health;

const HELP: &str = "\
rocker-cli: Windows desktop tools, lighting, and mouse settings.

  rocker-cli devices                list connected input and lighting devices without sending commands
  rocker-cli status                 report status (private builds also read devices)
  rocker-cli status --json          report settings and tray state without reading devices
  rocker-cli status --json --check TOOL   also run a diagnostic (pc, search, clipboard, mic, volume, disk, apps, all)
  rocker-cli --version [--json]     report the installed version
  rocker-cli scan --help            add up a drive or folder without opening a window
  rocker-cli priority --help        run an opted-in Windows backup or sort at lower priority
  rocker-cli light 00DCFF           colour, or \"off\"
  rocker-cli effect breathing 00DCFF      off, solid, breathing or starlight (0 to 2 colours), wave, wheel,
                                    spectrum, reactive
       --direction left|right       for wave and wheel
       --speed slow|normal|fast     for wave, wheel, and starlight
       --time 1-4                   for reactive: how long a key stays lit
  rocker-cli paint 00DCFF \"all keys\" FF7A1A wasd arrows FF2A2A esc
                                    keys and groups in the colour before them, and the rest dark
  rocker-cli brightness 60          0 to 100
       --only keyboard mousemat board ram   for light, effect, and brightness
  rocker-cli mouse --dpi 1250 --rate 1000     until the mouse is unplugged

  rocker-cli looks                  list the saved looks
  rocker-cli use NAME               put a look on
  rocker-cli forget NAME
  rocker-cli apply                  put back the last colours and mouse settings

The mouse's own memory. These only show what would change, unless --write is added, which is permanent:
  rocker-cli mouse store            every DPI level 1250, at 1000 Hz, in both profiles
       --dpi 1250 --rate 1000       or another speed
  rocker-cli mouse restore          put back the newest copy, or --copy FILE
  rocker-cli mouse change --levels 800,1250,3200 --default 1250 --shift 800 --rate 1000 --button back=ctrl+c
  rocker-cli mouse memory           all of it as JSON
  rocker-cli mouse buttons          list button and action names

This PC. Reads only:
  rocker-cli pc                     every app, with columns that add up to the PC's total
  rocker-cli pc parts               the same, with what each app is made of
  rocker-cli pc startup             what starts with Windows, scheduled tasks included

  --home FOLDER                     use the settings, log, and backup in this folder
";

struct Args(Vec<String>);

impl Args {
    fn flag(&mut self, name: &str) -> bool {
        let found = self.0.iter().position(|a| a == name);
        found.map(|i| self.0.remove(i)).is_some()
    }

    fn value(&mut self, name: &str) -> Result<Option<String>> {
        let Some(i) = self.0.iter().position(|a| a == name) else { return Ok(None) };
        if i + 1 >= self.0.len() {
            return Err(Error::Invalid(format!("{name} needs a value")));
        }
        self.0.remove(i);
        Ok(Some(self.0.remove(i)))
    }

    fn number(&mut self, name: &str) -> Result<Option<u16>> {
        self.value(name)?.map(|v| number(&v)).transpose()
    }

    /// Everything after --only up to the next option.
    fn only(&mut self) -> Result<Vec<LightId>> {
        let Some(i) = self.0.iter().position(|a| a == "--only") else { return Ok(LightId::ALL.to_vec()) };
        self.0.remove(i);
        let mut ids = Vec::new();
        while i < self.0.len() && !self.0[i].starts_with("--") {
            ids.push(LightId::parse(&self.0.remove(i))?);
        }
        if ids.is_empty() { Err(Error::Invalid("--only needs keyboard, mousemat, board, or ram".into())) } else { Ok(ids) }
    }

    fn next(&mut self, what: &str) -> Result<String> {
        if self.0.is_empty() { Err(Error::Invalid(format!("this needs {what}"))) } else { Ok(self.0.remove(0)) }
    }

    fn end(self) -> Result<()> {
        match self.0.first() {
            None => Ok(()),
            Some(extra) => Err(Error::Invalid(format!("don't know what \"{extra}\" is for"))),
        }
    }
}

fn number(text: &str) -> Result<u16> {
    text.trim().parse().map_err(|_| Error::Invalid(format!("\"{text}\" isn't a number this can use")))
}

fn look_of(ids: &[LightId], light: &Light) -> Look {
    let mut look = Look::default();
    ids.iter().for_each(|&id| look.set(id, Some(light.clone())));
    look
}

fn report(outcomes: Vec<(LightId, Outcome)>) -> bool {
    outcomes.iter().for_each(|(id, o)| print_outcome(id.name(), o));
    outcomes.iter().all(|(_, o)| !matches!(o, Outcome::Failed(_)))
}

fn print_outcome(who: &str, o: &Outcome) {
    let failed = if matches!(o, Outcome::Failed(_)) { "FAILED, " } else { "" };
    println!("{who}: {failed}{}", o.text());
}

fn main() -> ExitCode {
    desk_control::place::guard_dlls();
    let mut args = Args(std::env::args().skip(1).collect());
    match args.0.first().map(String::as_str) {
        Some("scan") => std::process::exit(desk_tools::disk::run::command(&args.0[1..])),
        Some("priority") => return run_priority(&args.0[1..]),
        Some("--version") => {
            args.0.remove(0);
            let json = args.flag("--json");
            if let Err(e) = args.end() { return usage(&e); }
            let version = env!("CARGO_PKG_VERSION");
            if json { println!("{}", serde_json::json!({"name": "Rocker", "version": version})); }
            else { println!("Rocker {version}"); }
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    let home = match args.value("--home") {
        Ok(h) => h.map(PathBuf::from),
        Err(e) => return usage(&e),
    };
    if args.0.is_empty() || args.flag("--help") || args.flag("-h") {
        print!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let command = args.0.remove(0);
    let engine = Engine::new(home);
    match run(&engine, &command, args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => {
            eprintln!("Details are in {}", engine.log().path().display());
            ExitCode::FAILURE
        }
        Err(e @ Error::Invalid(_)) => usage(&e),
        Err(e) => {
            engine.log().line(&format!("FAILED {command}: {e}"));
            eprintln!("rocker-cli: {e}");
            ExitCode::FAILURE
        }
    }
}

const PRIORITY_HELP: &str = "\
rocker-cli priority [--json] -- ROBOCOPY.EXE SOURCE BACKUP
rocker-cli priority [--json] -- SORT.EXE INPUT /o OUTPUT

Use the full paths to the Windows utilities and turn their rules on in Apps
→ Background priority. Start the command from Windows Command Prompt,
Windows PowerShell, or a verified scheduled task outside the job queue.

Robocopy copies new and newer files to an existing, separate backup folder.
It skips junctions and never deletes or moves files. Sort needs two file paths.
The child runs without a window or inherited terminal output. --json reports
whether the run succeeded and the child’s Windows exit code.
";

fn run_priority(words: &[String]) -> ExitCode {
    if words == ["--help"] || words == ["-h"] {
        print!("{PRIORITY_HELP}");
        return ExitCode::SUCCESS;
    }
    let json = words.first().is_some_and(|word| word == "--json");
    let [separator, program, args @ ..] = &words[usize::from(json)..] else {
        return priority_problem(json, "Supply --, the full program path and its arguments.", 2);
    };
    if separator != "--" {
        return priority_problem(json, "Put -- before the full program path.", 2);
    }
    if desk_control::fake::on() {
        return priority_problem(json, "Test copies never start a live batch process.", 1);
    }
    let Ok(exe) = std::env::current_exe() else {
        return priority_problem(json, "Rocker couldn’t verify its own file.", 1);
    };
    let home = desk_control::place::home_for(&exe);
    match priority_process::run(&home, program, args) {
        Ok((batch, code)) => {
            let ok = batch.success(code);
            if json {
                println!("{}", serde_json::json!({"ok": ok, "status": "finished", "exit_code": code}));
            } else {
                println!("Batch utility finished with code {code}.");
            }
            if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
        }
        Err(why) => priority_problem(json, &why, 1),
    }
}

fn priority_problem(json: bool, why: &str, code: u8) -> ExitCode {
    if json { println!("{}", serde_json::json!({"ok": false, "status": "failed", "error": why})); }
    else { eprintln!("rocker-cli priority: {why}"); }
    ExitCode::from(code)
}

fn usage(e: &Error) -> ExitCode {
    eprintln!("rocker-cli: {e}\nRun \"rocker-cli --help\" for the commands.");
    ExitCode::from(2)
}

fn run(engine: &Engine, command: &str, mut args: Args) -> Result<bool> {
    match command {
        "devices" => {
            args.end()?;
            list_devices();
            Ok(true)
        }
        "status" => {
            let json = args.flag("--json");
            let check = args.value("--check")?;
            args.end()?;
            if json { return health::report(engine, check.as_deref()); }
            if check.is_some() { return Err(Error::Invalid("--check requires status --json".into())); }
            if !desk_control::PRIVATE_BUILD { return health::report(engine, None); }
            status(engine);
            Ok(true)
        }
        "light" => {
            let ids = args.only()?;
            let text = args.next("a colour like 00DCFF, or off")?;
            args.end()?;
            let effect = if text.eq_ignore_ascii_case("off") { Effect::Off } else { Effect::Solid(Colour::parse(&text)?) };
            Ok(report(engine.set_lights(&look_of(&ids, &Light { effect, brightness: None }))))
        }
        "effect" => {
            let ids = args.only()?;
            let direction = match args.value("--direction")?.as_deref() {
                None => None,
                Some("left") => Some(Direction::Left),
                Some("right") => Some(Direction::Right),
                Some(other) => return Err(Error::Invalid(format!("direction is left or right, not \"{other}\""))),
            };
            let speed = match args.value("--speed")?.as_deref() {
                None => None,
                Some("slow") => Some(Speed::Slow),
                Some("normal") => Some(Speed::Normal),
                Some("fast") => Some(Speed::Fast),
                Some(other) => return Err(Error::Invalid(format!("speed is slow, normal, or fast, not \"{other}\""))),
            };
            let time = args.number("--time")?.map(|t| t.min(255) as u8);
            let name = args.next("an effect name")?;
            let colours = args.0.drain(..).map(|c| Colour::parse(&c)).collect::<Result<Vec<_>>>()?;
            let effect = build_effect(&name, &colours, direction, time, speed)?;
            Ok(report(engine.set_lights(&look_of(&ids, &Light { effect, brightness: None }))))
        }
        "paint" => {
            let (mut painting, mut colour) = (Painting::default(), None);
            for word in args.0.drain(..) {
                match (Colour::parse(&word), colour) {
                    (Ok(c), _) => colour = Some(c),
                    (Err(_), Some(c)) => painting.set(&keys::find(&word)?, Some(c)),
                    (Err(e), None) => return Err(e),
                }
            }
            let light = Light { effect: Effect::Painted(painting), brightness: None };
            Ok(report(engine.set_lights(&look_of(&[LightId::Keyboard], &light))))
        }
        "brightness" => {
            let ids = args.only()?;
            let percent = check_percent(number(&args.next("a percentage")?)?.min(255) as u8)?;
            args.end()?;
            Ok(report(engine.set_brightness(&ids, percent)))
        }
        "mouse" => match args.0.first().map(String::as_str) {
            Some("store" | "restore" | "change" | "memory" | "buttons") => {
                let what = args.0.remove(0);
                mouse_memory(engine, &what, args)
            }
            _ => {
                let (dpi, rate) = (args.number("--dpi")?, args.number("--rate")?);
                args.end()?;
                if dpi.is_some_and(|d| !(100..=25600).contains(&d)) {
                    return Err(Error::Invalid("DPI runs from 100 to 25600".into()));
                }
                let outcome = engine.set_mouse(dpi, rate, true);
                print_outcome("mouse", &outcome);
                Ok(!matches!(outcome, Outcome::Failed(_)))
            }
        },
        "looks" => {
            args.end()?;
            let s = engine.settings()?;
            for (name, look) in s.looks.iter() {
                println!("{name}{}", if s.look.as_ref() == Some(name) { " (in use)" } else { "" });
                for id in LightId::ALL {
                    if let Some(l) = look.get(id) {
                        println!("  {}: {l}", id.name());
                    }
                }
            }
            Ok(true)
        }
        "use" => {
            let name = args.next("the look's name")?;
            args.end()?;
            Ok(report(engine.use_look(&name)?))
        }
        "forget" => {
            let name = args.next("the look's name")?;
            args.end()?;
            engine.forget_look(&name)?;
            println!("forgot \"{name}\"");
            Ok(true)
        }
        "apply" => {
            args.end()?;
            let good = engine.put_back(&LightId::ALL, Duration::from_secs(60), &|| false);
            println!("{}", if good { "done" } else { "something didn't come back" });
            Ok(good)
        }
        "pc" => {
            let what = if args.0.is_empty() { String::new() } else { args.0.remove(0) };
            args.end()?;
            match what.as_str() {
                "startup" => {
                    for s in pc::starts::list() {
                        let app = if s.part_of_windows { "part of Windows" } else { s.app.as_deref().unwrap_or("") };
                        println!("{:<4}{:<52}{:<34}{app}", if s.on { "on" } else { "off" }, s.name, s.how.text());
                    }
                    Ok(true)
                }
                "" | "parts" => this_pc(what == "parts").map(|()| true),
                other => Err(Error::Invalid(format!("rocker-cli pc doesn't know \"{other}\""))),
            }
        }
        other => Err(Error::Invalid(format!("no command called \"{other}\""))),
    }
}

fn this_pc(parts: bool) -> Result<()> {
    let mut reader = Reader::new(true);
    reader.patience = Duration::from_secs(1);
    let start = std::time::Instant::now();
    reader.read()?;
    let first = start.elapsed();
    let net = read::network();
    std::thread::sleep(Duration::from_secs(2));
    let start = std::time::Instant::now();
    let s = reader.read()?;
    let took = start.elapsed();
    let row = |name: &str, u: &pc::Use| {
        let graphics = if u.graphics == 0 { "0".into() } else { pc::size(u.graphics) };
        println!("{name:<48}{:>6}{:>10}{:>8}{graphics:>10}{:>11}", u.processes, pc::size(u.memory), pc::share(u.processor), pc::speed(u.files));
    };
    println!("{:<48}{:>6}{:>10}{:>8}{:>10}{:>11}", "App", "Procs", "Memory", "Proc.", "Graphics", "Files");
    for a in &s.apps {
        row(&a.name, &a.using);
        if parts {
            a.parts.iter().for_each(|p| row(&format!("    {}", p.name), &p.using));
        }
    }
    let t = &s.totals;
    let card = t.card.clone().unwrap_or_default();
    let used = pc::Use { processes: t.processes, memory: t.memory_used, processor: t.processor, graphics: card.used, files: t.files };
    row("The whole PC", &used);
    let sum = s.apps.iter().fold((0, 0.0), |(m, p), a| (m + a.using.memory, p + a.using.processor));
    println!("\nRows add up to {} and {}", pc::size(sum.0), pc::share(sum.1));
    println!("Memory: {} of {}, promised {} of {}", pc::size(t.memory_used), pc::size(t.memory), pc::size(t.promised), pc::size(t.promise_limit));
    if t.card.is_some() {
        println!("{}: {}% busy, {} of {}, {} C", card.name, card.busy, pc::size(card.used), pc::size(card.memory), card.celsius);
    }
    read::space().iter().for_each(|d| println!("{} {} free of {}", d.letter, pc::size(d.free), pc::size(d.size)));
    if let (Some(a), Some(b)) = (net, read::network()) {
        println!("Network: {:.1} Mbps down, {:.1} up", (b.0 - a.0) as f64 * 4e-6, (b.1 - a.1) as f64 * 4e-6);
    }
    println!("Read in {:.1} ms, and in {:.0} ms the first time, when it looks at every program's file", took.as_secs_f64() * 1000.0, first.as_secs_f64() * 1000.0);
    Ok(())
}

fn list_devices() -> Vec<desk_control::hid::Peripheral> {
    let attached = desk_control::hid::connected();
    for device in &attached {
        let controls = if device.control == 0 { "Windows" } else { "Rocker" };
        println!("{}: {} ({controls})", device.kind, device.name);
    }
    if attached.is_empty() { println!("No accessible HID devices found."); }
    attached
}

fn status(engine: &Engine) {
    let attached = list_devices();
    let (lights, mouse) = engine.devices();
    for (id, state) in lights {
        let name = id.name();
        match state {
            Err(Error::NotFound(_)) if !attached.iter().any(|d| d.control == match id {
                LightId::Keyboard => 1, LightId::Mousemat => 2, LightId::Board => 3, LightId::Ram => 5,
            }) => (),
            Err(e) => println!("{name}: {e}"),
            Ok(s) => {
                let doing = match (&s.light, &s.note) {
                    (Some(l), _) if matches!(id, LightId::Board | LightId::Ram) => format!("last sent {l}"),
                    (Some(l), _) => l.to_string(),
                    (None, Some(note)) => note.clone(),
                    (None, None) => "nothing sent from here yet".into(),
                };
                if s.firmware.is_empty() { println!("{name}: {doing}"); }
                else { println!("{name}: firmware {}, {doing}", s.firmware); }
            }
        }
    }
    match mouse {
        Err(Error::NotFound(_)) if !attached.iter().any(|d| d.control == 4) => (),
        Err(e) => println!("mouse: {e}"),
        Ok(m) => {
            let mode = match m.mode {
                Mode::Onboard => "onboard memory".to_string(),
                Mode::Software => "software".to_string(),
                Mode::Unknown(n) => format!("unknown mode {n}"),
            };
            println!("mouse: {} DPI, {} Hz (can do {:?}), control: {mode}", m.dpi, m.rate, m.rates);
        }
    }
}

fn mouse_memory(engine: &Engine, what: &str, mut args: Args) -> Result<bool> {
    let write = args.flag("--write");
    match what {
        "memory" => {
            args.end()?;
            println!("{}", engine.read_memory()?.to_json());
            Ok(true)
        }
        "buttons" => {
            args.end()?;
            println!("buttons: {}", BUTTONS.join(", "));
            println!("actions: {}", Action::names().collect::<Vec<_>>().join(", "));
            println!("or a key, with any of ctrl, shift, alt, and win: ctrl+c, alt+left-arrow, f13");
            Ok(true)
        }
        "store" => {
            let (dpi, rate) = (args.number("--dpi")?.unwrap_or(1250), args.number("--rate")?.unwrap_or(1000));
            args.end()?;
            store(engine, engine.plan_one_speed(dpi, rate)?, write)
        }
        "restore" => {
            let copy = args.value("--copy")?.map(PathBuf::from);
            args.end()?;
            let (from, plan) = engine.plan_restore(copy.as_deref())?;
            println!("from {}", from.display());
            store(engine, plan, write)
        }
        _ => {
            let mut change = Change {
                rate: args.number("--rate")?,
                default_dpi: args.number("--default")?,
                shift_dpi: args.number("--shift")?,
                ..Default::default()
            };
            if let Some(levels) = args.value("--levels")? {
                change.levels = Some(levels.split(',').map(number).collect::<Result<_>>()?);
            }
            while let Some(pair) = args.value("--button")? {
                let (button, action) =
                    pair.split_once('=').ok_or_else(|| Error::Invalid("--button looks like back=ctrl+c".into()))?;
                change.buttons.push((button_number(button)?, Action::parse(action)?));
            }
            args.end()?;
            store(engine, engine.plan_change(&change)?, write)
        }
    }
}

/// Show a plan, byte by byte, and only do it when asked to.
fn store(engine: &Engine, plan: Plan, write: bool) -> Result<bool> {
    if plan.changes.is_empty() {
        println!("The mouse's memory already says this, so there's nothing to write to it.");
    }
    for c in &plan.changes {
        println!("profile {}:", c.sector);
        differences(&c.before, &c.after).iter().for_each(|d| println!("  {d}"));
        for (i, (a, b)) in c.before.iter().zip(&c.after).enumerate().filter(|(_, (a, b))| a != b) {
            println!("  byte {i}: {} -> {}", hex(&[*a]), hex(&[*b]));
        }
    }
    if !write {
        println!("Dry run: nothing was written. Add --write to do it.");
        return Ok(true);
    }
    let Stored { copy, dpi, rate } = engine.store_memory(&plan)?;
    println!("A copy of the old memory is in {}", copy.display());
    println!("Stored. Every byte reads back right, and from its own memory the mouse says {dpi} DPI, {rate} Hz.");
    Ok(true)
}
