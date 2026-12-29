//! The mouse's own memory and the sign-in run, against the stand-in devices. Never a real one.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use desk_control::engine::{Engine, Outcome};
use desk_control::error::{Error, hex};
use desk_control::hid;
use desk_control::look::{Colour, Light, LightId, Look};
use desk_control::memory::{self, Memory, StoredProfile};
use desk_control::mouse::{Mode, Mouse};
use desk_control::onboard::{self, Action, Profile};
use desk_control::settings::{self, MouseSettings, Settings};

/// The tests share one set of stand-ins, so they run one after the other.
static TURN: Mutex<()> = Mutex::new(());

/// A synthetic profile with five levels, an eleven-button layout, and bytes that must survive a write.
fn sector(levels: [u16; 5], seed: u8) -> Vec<u8> {
    let mut s: Vec<u8> = (0..255u16).map(|i| (i as u8).wrapping_mul(7) ^ seed).collect();
    (s[0], s[1], s[2]) = (2, 2, 0);
    levels.iter().enumerate().for_each(|(i, l)| s[3 + i * 2..5 + i * 2].copy_from_slice(&l.to_le_bytes()));
    s[32..36].copy_from_slice(&[0x80, 1, 0, 1]);
    let sum = onboard::checksum(&s[..253]);
    s[253..].copy_from_slice(&sum.to_be_bytes());
    s
}

fn begin() -> (MutexGuard<'static, ()>, &'static PathBuf) {
    static FOLDER: OnceLock<PathBuf> = OnceLock::new();
    let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let folder = FOLDER.get_or_init(|| {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("desk-control-memory");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut directory = vec![0xFF; 255];
        directory[..12].copy_from_slice(&[0, 1, 1, 0, 0, 2, 1, 0, 0, 3, 0, 0]);
        let profile = |sector: u16, enabled, raw: Vec<u8>| StoredProfile {
            sector,
            enabled,
            rate_hz: None,
            dpi_levels: vec![],
            default_dpi: None,
            buttons: vec![],
            raw: hex(&raw),
        };
        let memory = Memory {
            slots: 5,
            button_count: 11,
            sector_size: 255,
            directory: hex(&directory),
            profiles: vec![
                profile(1, true, sector([800, 1200, 1600, 2400, 3200], 3)),
                profile(2, true, sector([400, 800, 1250, 1600, 0], 9)),
                profile(3, false, sector([800, 1200, 1600, 2400, 3200], 27)),
            ],
        };
        fs::write(dir.join("memory.json"), memory.to_json()).unwrap();
        desk_control::fake::start(&dir);
        dir
    });
    for left in ["ram-open-timeout", "ram-show.bin", "gone.txt", "ghub-running.txt", "ram-fault.txt", "game.txt"] {
        let _ = fs::remove_file(folder.join(left));
    }
    let _ = fs::remove_dir_all(folder.join("backup")); // another test's copies
    (turn, folder)
}

fn mouse() -> Mouse {
    Mouse::open(&hid::enumerate()).unwrap()
}

#[test]
fn storing_one_speed_changes_only_the_speeds_and_can_be_put_back() {
    let (_turn, folder) = begin();
    let mouse = mouse();
    let before = mouse.read_memory().unwrap();
    let plan = memory::plan_one_speed(&mouse, 1250, 1000).unwrap();
    assert_eq!(plan.changes.iter().map(|c| c.sector).collect::<Vec<_>>(), [1, 2], "only the enabled ones");
    assert_eq!(mouse.read_memory().unwrap(), before, "a plan writes nothing");
    for c in &plan.changes {
        let changed: Vec<usize> = (0..255).filter(|&i| c.before[i] != c.after[i]).collect();
        assert!(changed.iter().all(|i| *i == 0 || (3..13).contains(i) || *i >= 253), "{changed:?}");
        assert!(onboard::intact(&c.after));
        let now = Profile::read(&c.after);
        assert_eq!((now.rate, now.levels, now.default_dpi, now.shift_dpi), (Some(1000), vec![1250; 5], Some(1250), Some(1250)));
        assert_eq!(now.buttons, Profile::read(&c.before).buttons);
    }

    let backups = folder.join("backup");
    fs::write(folder.join("ghub-running.txt"), "").unwrap();
    let no = memory::store(&mouse, &plan, &backups, "refused", &|_| {}).unwrap_err().to_string();
    assert!(no.contains("G HUB") && !backups.exists(), "{no}");
    assert_eq!(mouse.read_memory().unwrap(), before);
    fs::remove_file(folder.join("ghub-running.txt")).unwrap();

    let copy = memory::store(&mouse, &plan, &backups, "2026-12-26-0100", &|_| {}).unwrap();
    assert_eq!(memory::read_copy(&copy).unwrap(), before);
    assert_eq!((mouse.mode().unwrap(), mouse.dpi().unwrap(), mouse.rate().unwrap()), (Mode::Onboard, 1250, 1000));
    for (now, was) in mouse.read_memory().unwrap().profiles.iter().zip(&before.profiles) {
        let want = plan.changes.iter().find(|c| c.sector == now.sector).map_or(was.raw.clone(), |c| hex(&c.after));
        assert_eq!(now.raw, want, "profile {}", now.sector);
    }

    // An old plan mustn't be used on a memory that has moved on.
    let stale = memory::store(&mouse, &plan, &backups, "stale", &|_| {}).unwrap_err().to_string();
    assert!(stale.contains("changed since"), "{stale}");

    let (path, saved) = memory::newest_copy(&backups).unwrap();
    assert_eq!(path, copy);
    let back = memory::plan_restore(&mouse, &saved).unwrap();
    memory::store(&mouse, &back, &backups, "2026-12-26-0200", &|_| {}).unwrap_or_else(|e| {
        // Its first profile starts on 1600 DPI at 500 Hz, so that's what it has to say afterwards.
        panic!("{e}")
    });
    assert_eq!(mouse.read_memory().unwrap(), before);
}

#[test]
fn a_write_that_goes_wrong_is_put_back() {
    let (_turn, folder) = begin();
    let mouse = mouse();
    let before = mouse.read_memory().unwrap();
    mouse.set_mode(Mode::Software).unwrap();
    mouse.set_dpi(1250).unwrap();
    mouse.set_rate(1000).unwrap();
    let plan = memory::plan_one_speed(&mouse, 1250, 1000).unwrap();
    fs::write(folder.join("bad-write.txt"), "").unwrap();
    let why = memory::store(&mouse, &plan, &folder.join("backup-bad"), "one", &|_| {}).unwrap_err().to_string();
    assert!(why.contains("byte 7 of profile 1") && why.contains("old settings are back"), "{why}");
    assert_eq!(mouse.read_memory().unwrap(), before);
    assert_eq!((mouse.mode().unwrap(), mouse.dpi().unwrap(), mouse.rate().unwrap()), (Mode::Software, 1250, 1000));
}

#[test]
fn synthetic_profiles_plan_cleanly() {
    let (_turn, folder) = begin();
    let memory = memory::read_copy(&folder.join("memory.json")).unwrap();
    let limits = onboard::Limits { rates: vec![125, 250, 500, 1000], dpi: (100, 25600, 50) };
    for p in &memory.profiles {
        let before = p.bytes().unwrap();
        assert!(onboard::intact(&before), "fixture profile {}", p.sector);
        let after = onboard::one_speed(&before, 1250, 1000, &limits).unwrap();
        assert!(onboard::intact(&after), "planned fixture profile {}", p.sector);
        assert!((0..255).all(|i| before[i] == after[i] || i == 0 || (3..13).contains(&i) || i >= 253));
        assert_eq!(onboard::differences(&before, &after).iter().filter(|d| d.contains("button")).count(), 0);
    }
}

#[test]
fn signing_in_puts_everything_back_and_waits_for_a_late_device() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    let mut s = Settings::default();
    assert!(s.sign_in, "on unless he turns it off");
    let pink = Light { brightness: Some(60), ..Light::solid(Colour(0xFF, 0x2F, 0xB3)) };
    LightId::ALL.into_iter().for_each(|id| s.last.set(id, Some(pink.clone())));
    s.mouse = Some(MouseSettings { dpi: 1600, rate: 500, software_mode: true });
    settings::save(folder, &s).unwrap();
    mouse().set_mode(Mode::Onboard).unwrap();
    let speed = || (mouse().dpi().unwrap(), mouse().rate().unwrap());
    let was = speed();

    fs::write(folder.join("gone.txt"), "mousemat").unwrap();
    let plug_in = thread::spawn(move || {
        thread::sleep(Duration::from_millis(1500));
        fs::remove_file(folder.join("gone.txt")).unwrap();
    });
    assert!(engine.put_back(&LightId::ALL, Duration::from_secs(10), &|| false));
    plug_in.join().unwrap();
    for (id, state) in engine.devices().0 {
        assert_eq!(state.unwrap().light.as_ref(), Some(&pink), "{}", id.name());
    }
    assert_eq!((mouse().mode().unwrap(), speed()), (Mode::Onboard, was), "its own memory stays in charge");

    fs::write(folder.join("gone.txt"), "board").unwrap();
    assert!(!engine.put_back(&LightId::ALL, Duration::ZERO, &|| false), "gives up and says so");
    let start = std::time::Instant::now();
    assert!(!engine.put_back(&LightId::ALL, Duration::from_secs(60), &|| true), "something newer was asked for");
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn the_tray_menu_switches_off_and_back_on() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    let mut s = Settings::default();
    let pink = Colour(0xFF, 0x2F, 0xB3);
    LightId::ALL.into_iter().for_each(|id| s.last.set(id, Some(Light { brightness: Some(60), ..Light::solid(pink) })));
    settings::save(folder, &s).unwrap();
    let seen = || LightId::ALL.map(|id| engine.settings().unwrap().last.get(id).unwrap().clone());

    engine.lights_off().unwrap();
    assert!(engine.settings().unwrap().all_off());
    engine.lights_on().unwrap();
    for (light, (id, state)) in seen().into_iter().zip(engine.devices().0) {
        assert_eq!(light, Light { brightness: Some(60), ..Light::solid(pink) });
        assert_eq!(state.unwrap().light, Some(light), "{}", id.name());
    }
}

#[test]
fn locking_the_pc_puts_the_lights_out_only_if_he_asked() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    let mut s = Settings::default();
    let pink = Light { brightness: Some(60), ..Light::solid(Colour(0xFF, 0x2F, 0xB3)) };
    LightId::ALL.into_iter().for_each(|id| s.last.set(id, Some(pink.clone())));
    settings::save(folder, &s).unwrap();
    engine.locked().unwrap();
    assert!(!engine.settings().unwrap().all_off(), "not unless he asked for it");

    s.lock_off = true;
    settings::save(folder, &s).unwrap();
    engine.locked().unwrap();
    engine.locked().unwrap();
    assert!(engine.settings().unwrap().all_off());
    engine.unlocked().unwrap();
    assert!(LightId::ALL.iter().all(|id| engine.settings().unwrap().last.get(*id) == Some(&pink)));

    // Lights he switched off himself stay off.
    engine.lights_off().unwrap();
    engine.locked().unwrap();
    engine.unlocked().unwrap();
    assert!(engine.settings().unwrap().all_off());
}

#[test]
fn the_window_saves_only_what_he_changed() {
    let (_turn, _) = begin();
    let engine = Engine::new(None);
    let before = engine.read_memory().unwrap();
    let was = engine.mouse_choices().unwrap();
    let mut now = was.clone();
    (now.levels[1], now.levels[2]) = (1600, 1600); // two the same is fine
    now.start = 1;
    now.buttons[8] = Action::parse("play-pause").unwrap();
    let copy = engine.store_choices(&was, &now).unwrap().copy;
    assert_eq!(engine.mouse_choices().unwrap(), now);
    let after = engine.read_memory().unwrap();
    for (a, b) in before.profiles.iter().zip(&after.profiles) {
        let (a, b) = (a.bytes().unwrap(), b.bytes().unwrap());
        let changed: Vec<usize> = (0..253).filter(|i| a[*i] != b[*i]).collect();
        assert!(changed.iter().all(|i| [1, 5, 6, 7, 8].contains(i) || (64..68).contains(i)), "{changed:?}");
    }
    assert_eq!(before.profiles[2].raw, after.profiles[2].raw, "one that's switched off is left alone");

    now.buttons[0] = Action::parse("right").unwrap();
    assert!(engine.store_choices(&was, &now).unwrap_err().to_string().contains("left click"));
    let plan = engine.plan_restore(Some(&copy)).unwrap().1;
    // Straight after the last one, so usually in the same second.
    let second = engine.store_memory(&plan).unwrap().copy;
    assert!(second > copy && copy.exists() && second.exists(), "each store keeps its own copy");
    assert_eq!(engine.plan_restore(None).unwrap().0, second, "the newest one is found");
    assert_eq!(engine.read_memory().unwrap(), before);
}

#[test]
fn a_colour_for_the_memory_waits_for_a_game_and_then_goes_out() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    settings::save(folder, &Settings::default()).unwrap();
    let pink = Look { ram: Some(Light { brightness: Some(60), ..Light::solid(Colour(0xFF, 0x2F, 0xB3)) }), ..Look::default() };
    let sent = || fs::read_to_string(folder.join("sent.log")).unwrap_or_default().lines().filter(|l| l.contains(" ram ")).count();
    fs::write(folder.join("game.txt"), "FC27.exe").unwrap();
    let done = engine.set_lights(&pink);
    assert!(matches!(&done[..], [(LightId::Ram, Outcome::Skipped(why))] if why.contains("FC27.exe")), "{done:?}");
    let now = engine.settings().unwrap();
    assert!(now.ram_waits && now.last.ram == pink.ram);
    fs::remove_file(folder.join("game.txt")).unwrap();
    let before = sent();
    engine.send_waiting();
    assert!(!engine.settings().unwrap().ram_waits);
    assert_eq!(sent(), before + 1);
    engine.send_waiting();
    assert_eq!(sent(), before + 1, "nothing is waiting any more");
}

#[test]
fn a_failed_memory_command_stops_before_the_first_retry_and_is_logged() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    let mut settings = Settings::default();
    settings.last.ram = Some(Light::solid(Colour(1, 2, 3)));
    let sent = || fs::read_to_string(folder.join("sent.log")).unwrap_or_default().lines().filter(|l| l.contains(" ram ")).count();
    for fault in ["send", "read", "lost", "mismatch"] {
        settings.ram_waits = true;
        settings::save(folder, &settings).unwrap();
        fs::write(folder.join("ram-fault.txt"), fault).unwrap();
        let before = sent();
        let log = || fs::read_to_string(engine.log().path()).unwrap_or_default();
        let from = log().len();
        assert!(!engine.put_back(&[LightId::Ram], Duration::from_secs(60), &|| panic!("retried {fault}")));
        let lines = &log()[from..];
        assert_eq!(lines.matches("FAILED ram:").count(), 1, "{fault}: {lines}");
        assert!(lines.contains("FAILED put back"), "{fault}: {lines}");
        engine.send_waiting();
        assert_eq!(sent(), before + 1, "a game that ended mustn't replay a failed {fault}");
    }
}

/// A colour waits for a game. Then another one fails, and the waiting one mustn't go out by itself after that.
#[test]
fn a_failure_ends_what_was_waiting_too() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    let (first, second) = (Light::solid(Colour(1, 2, 3)), Light::solid(Colour(4, 5, 6)));
    let sent = || fs::read_to_string(folder.join("sent.log")).unwrap_or_default().matches(" ram ").count();
    let failed: Result<(), Error> = Err(Error::Refused("the helper lost its reply".into()));
    for in_the_window in [true, false] {
        for fault in ["send", "read", "lost", "mismatch"] {
            settings::save(folder, &Settings::default()).unwrap();
            engine.settled(LightId::Ram, &first, &Err::<(), _>(Error::Waiting("a game".into()))).unwrap();
            assert!(engine.settings().unwrap().ram_waits);
            fs::write(folder.join("ram-fault.txt"), fault).unwrap();
            if in_the_window {
                engine.settled(LightId::Ram, &second, &failed).unwrap();
            } else {
                let done = engine.set_lights(&Look { ram: Some(second.clone()), ..Look::default() });
                assert!(matches!(&done[..], [(LightId::Ram, Outcome::Failed(_))]), "{done:?}");
            }
            fs::remove_file(folder.join("ram-fault.txt")).unwrap();
            let before = sent();
            engine.send_waiting();
            assert_eq!(sent(), before, "{fault}, in the window: {in_the_window}");
        }
    }
}

/// These three never reached the helper's wires, so the tray sends the colour once it can, and only once.
#[test]
fn a_colour_that_never_went_out_waits_wherever_he_picked_it() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    let picked = Light { brightness: Some(80), ..Light::solid(Colour(4, 5, 6)) };
    let sent = || fs::read_to_string(folder.join("sent.log")).unwrap_or_default().matches(" ram ").count();
    let never = [Error::Waiting("a game".into()), Error::RamBusy("busy".into()), Error::NotFound("no helper".into())];
    for why in never {
        settings::save(folder, &Settings::default()).unwrap();
        engine.settled(LightId::Ram, &picked, &Err::<(), _>(why.clone())).unwrap();
        fs::write(folder.join("gone.txt"), "ram").unwrap();
        engine.send_waiting();
        assert!(engine.settings().unwrap().ram_waits, "still waiting while there's no helper");
        fs::remove_file(folder.join("gone.txt")).unwrap();
        let before = sent();
        engine.send_waiting();
        engine.send_waiting();
        assert_eq!(sent(), before + 1, "{why:?}");
        assert_eq!(engine.settings().unwrap().last.ram, Some(picked.clone()));
    }
    settings::save(folder, &Settings::default()).unwrap();
    fs::write(folder.join("ram-fault.txt"), "busy").unwrap();
    engine.set_lights(&Look { ram: Some(picked), ..Look::default() });
    fs::remove_file(folder.join("ram-fault.txt")).unwrap();
    let before = sent();
    engine.send_waiting();
    engine.send_waiting();
    assert_eq!(sent(), before + 1);
}

#[test]
fn asking_how_the_lights_are_never_reaches_the_memory() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    let mut s = Settings::default();
    s.last.ram = Some(Light { brightness: Some(80), ..Light::solid(Colour(1, 2, 3)) });
    settings::save(folder, &s).unwrap();
    let lines = || {
        let log = fs::read_to_string(folder.join("sent.log")).unwrap_or_default();
        ["ram-look", "ram-check", " ram "].map(|what| log.matches(what).count())
    };
    let before = lines();
    let ram = engine.devices().0.into_iter().find(|(id, _)| *id == LightId::Ram).unwrap().1.unwrap();
    assert_eq!((ram.light, lines()), (s.last.ram.clone(), before));
    // Dimming starts from the colour he picked. The one check is the one after it's sent.
    engine.set_brightness(&[LightId::Ram], 40);
    assert_eq!(lines(), [before[0], before[1] + 1, before[2] + 1]);
    assert_eq!(engine.settings().unwrap().last.ram, Some(Light { brightness: Some(40), ..Light::solid(Colour(1, 2, 3)) }));
}

#[test]
fn memory_failure_stays_failed_while_a_late_keyboard_recovers() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    let mut s = Settings::default();
    s.last = Look::all(Light::solid(Colour(1, 2, 3)));
    settings::save(folder, &s).unwrap();
    fs::write(folder.join("gone.txt"), "keyboard").unwrap();
    fs::write(folder.join("ram-fault.txt"), "send").unwrap();
    let log = || fs::read_to_string(engine.log().path()).unwrap_or_default();
    let from = log().len();
    let returned = std::cell::Cell::new(false);
    let ok = engine.put_back(&[LightId::Ram, LightId::Keyboard], Duration::from_secs(10), &|| {
        if !returned.replace(true) {
            assert!(log()[from..].contains("FAILED ram: the wires failed on send"), "log before waiting");
            fs::remove_file(folder.join("gone.txt")).unwrap();
            fs::remove_file(folder.join("ram-fault.txt")).unwrap();
        }
        false
    });
    let lines = &log()[from..];
    assert!(!ok && returned.get() && lines.contains("ok keyboard:") && lines.contains("FAILED put back"), "{lines}");
    assert!(!lines.contains("ok ram:"), "{lines}");
}

#[test]
fn a_slow_helper_can_start_on_the_next_try() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    let mut s = Settings::default();
    s.last.ram = Some(Light::solid(Colour(1, 2, 3)));
    settings::save(folder, &s).unwrap();
    let path = folder.join("ram-fault.txt");
    fs::write(&path, "starting").unwrap();
    let ok = engine.put_back(&[LightId::Ram], Duration::from_secs(10), &|| {
        if path.exists() { fs::remove_file(&path).unwrap(); }
        false
    });
    assert!(ok && !path.exists());
}

#[test]
fn a_controller_busy_three_times_at_sign_in_gets_one_colour_when_ready() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    let mut s = Settings::default();
    s.last.ram = Some(Light::solid(Colour(1, 2, 3)));
    settings::save(folder, &s).unwrap();
    let path = folder.join("ram-fault.txt");
    fs::write(&path, "busy").unwrap();
    let sent = || fs::read_to_string(folder.join("sent.log")).unwrap_or_default();
    let from = sent().len();
    let log = || fs::read_to_string(engine.log().path()).unwrap_or_default();
    let start = log().len();
    assert!(engine.put_back(&[LightId::Ram], Duration::from_secs(20), &|| {
        if path.exists() && sent()[from..].matches("ram-busy").count() == 3 {
            fs::remove_file(&path).unwrap();
        }
        false
    }));
    assert_eq!(sent()[from..].matches(" ram ").count(), 1);
    assert!(!engine.settings().unwrap().ram_waits);
    assert!(log()[start..].contains("ok put back") && !log()[start..].contains("FAILED"));
}

#[test]
fn a_controller_still_busy_at_the_deadline_waits_for_the_tray() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    let mut s = Settings::default();
    s.last.ram = Some(Light::solid(Colour(1, 2, 3)));
    settings::save(folder, &s).unwrap();
    let sent = || fs::read_to_string(folder.join("sent.log")).unwrap_or_default().matches(" ram ").count();
    let before = sent();
    for fault in ["starting", "busy"] {
        fs::write(folder.join("ram-fault.txt"), fault).unwrap();
        assert!(!engine.put_back(&[LightId::Ram], Duration::ZERO, &|| false));
        assert!(engine.settings().unwrap().ram_waits);
        assert_eq!(sent(), before);
    }
    fs::remove_file(folder.join("ram-fault.txt")).unwrap();
    engine.send_waiting();
    assert!(!engine.settings().unwrap().ram_waits);
    engine.send_waiting();
    assert_eq!(sent(), before + 1);
}

#[test]
fn without_the_helper_there_is_no_memory_light_and_nothing_fails() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    settings::save(folder, &Settings::default()).unwrap();
    fs::write(folder.join("gone.txt"), "ram").unwrap();
    let done = engine.set_lights(&Look::all(Light::solid(Colour(1, 2, 3))));
    fs::remove_file(folder.join("gone.txt")).unwrap();
    assert_eq!(done.len(), 3);
    assert!(done.iter().all(|(id, o)| *id != LightId::Ram && matches!(o, Outcome::Done(_))), "{done:?}");
    assert_eq!(engine.settings().unwrap().last.ram, None);
}

fn window_pick(light: &Light) -> Result<(), Error> {
    use desk_control::live::{Event, Live};
    let (tx, rx) = std::sync::mpsc::channel();
    let live = Live::start(std::array::from_fn(|_| (None, settings::Setup::default())), move |event| {
        if let Event::Settled { id: LightId::Ram, result, .. } = event { tx.send(result.map(|_| ())).unwrap(); }
    });
    live.set(LightId::Ram, light);
    live.finish();
    rx.recv_timeout(Duration::from_secs(2)).unwrap()
}

fn waiting_colour(folder: &Path, engine: &Engine) {
    settings::save(folder, &Settings::default()).unwrap();
    fs::write(folder.join("ram-fault.txt"), "busy").unwrap();
    engine.set_lights(&Look { ram: Some(Light::solid(Colour(1, 2, 3))), ..Look::default() });
    fs::remove_file(folder.join("ram-fault.txt")).unwrap();
}

fn ram_count(folder: &Path) -> usize {
    fs::read_to_string(folder.join("sent.log")).unwrap_or_default().matches(" ram ").count()
}

#[test]
fn delivery_undo_cannot_revive_cancelled_colour() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    waiting_colour(folder, &engine);
    let snap = engine.settings().unwrap().choices();
    fs::write(folder.join("ram-fault.txt"), "send").unwrap();
    engine.set_lights(&Look { ram: Some(Light::solid(Colour(2, 2, 3))), ..Look::default() });
    fs::remove_file(folder.join("ram-fault.txt")).unwrap();
    engine.edit_settings(|s| s.put_back_choices(&snap)).unwrap();
    let before = ram_count(folder);
    engine.send_waiting();
    assert_eq!(ram_count(folder), before);
}

#[test]
fn delivery_timeout_before_send_supersedes_pending() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    waiting_colour(folder, &engine);
    fs::write(folder.join("ram-open-timeout"), "").unwrap();
    let done = engine.set_lights(&Look { ram: Some(Light::solid(Colour(2, 2, 3))), ..Look::default() });
    fs::remove_file(folder.join("ram-open-timeout")).unwrap();
    assert!(matches!(done[0].1, Outcome::Failed(_)));
    let before = ram_count(folder);
    engine.send_waiting();
    assert_eq!(ram_count(folder), before);
}

#[test]
fn delivery_tray_rechecks_after_window_cancel() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    waiting_colour(folder, &engine);
    let (hold, at) = (folder.join("hold-offered"), folder.join("at-offered"));
    let _ = fs::remove_file(&at);
    fs::write(&hold, "").unwrap();
    let before = ram_count(folder);
    let tray = thread::Builder::new().name("test-tray".into()).spawn(|| Engine::new(None).send_waiting()).unwrap();
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while !at.exists() && std::time::Instant::now() < end { thread::sleep(Duration::from_millis(5)); }
    fs::write(folder.join("ram-open-timeout"), "").unwrap();
    assert!(matches!(window_pick(&Light::solid(Colour(2, 2, 3))), Err(Error::Timeout(_))));
    fs::remove_file(folder.join("ram-open-timeout")).unwrap();
    fs::remove_file(hold).unwrap();
    tray.join().unwrap();
    assert!(at.exists());
    assert_eq!(ram_count(folder), before);
}

#[test]
fn delivery_sign_in_retry_cannot_replace_a_newer_pick() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    waiting_colour(folder, &engine);
    let path = folder.join("ram-fault.txt");
    fs::write(&path, "busy").unwrap();
    let newer = Light::solid(Colour(7, 8, 9));
    let before = ram_count(folder);
    engine.put_back(&[LightId::Ram], Duration::from_secs(8), &|| {
        if path.exists() {
            fs::remove_file(&path).unwrap();
            engine.set_lights(&Look { ram: Some(newer.clone()), ..Look::default() });
        }
        false
    });
    assert_eq!(ram_count(folder), before + 1);
    assert_eq!(engine.settings().unwrap().last.ram.unwrap().effect, newer.effect);
}

#[test]
fn delivery_two_trays_can_only_claim_once() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    waiting_colour(folder, &engine);
    let before = ram_count(folder);
    let (hold, at) = (folder.join("hold-offered"), folder.join("at-offered"));
    let _ = fs::remove_file(&at);
    fs::write(&hold, "").unwrap();
    let trays = [0,1].map(|_|thread::Builder::new().name("test-tray".into()).spawn(|| Engine::new(None).send_waiting()).unwrap());
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while !at.exists() && std::time::Instant::now() < end { thread::sleep(Duration::from_millis(5)); }
    thread::sleep(Duration::from_millis(100));
    fs::remove_file(hold).unwrap();
    for tray in trays { tray.join().unwrap(); }
    assert!(at.exists());
    assert_eq!(ram_count(folder), before + 1);
}

#[test]
fn delivery_off_replaces_waiting_even_while_absent() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    for lock in [false, true] {
        waiting_colour(folder, &engine);
        fs::write(folder.join("gone.txt"), "ram").unwrap();
        if lock {
            engine.edit_settings(|s| s.lock_off = true).unwrap();
            engine.locked().unwrap();
        } else {
            engine.lights_off().unwrap();
        }
        fs::remove_file(folder.join("gone.txt")).unwrap();
        let before = ram_count(folder);
        engine.send_waiting();
        assert_eq!(ram_count(folder), before + 1);
        assert_eq!(engine.settings().unwrap().last.ram.unwrap().effect, desk_control::look::Effect::Off);
    }
}

fn red(n: u8) -> Light { Light::solid(Colour(n, 2, 3)) }

fn pick(engine: &Engine, n: u8) -> Outcome {
    engine.set_lights(&Look { ram: Some(red(n)), ..Look::default() }).remove(0).1
}

fn last_red(folder: &Path) -> Option<u8> {
    let bytes = fs::read(folder.join("ram-show.bin")).ok()?;
    match desk_ram::wire::Ask::read(&bytes) {
        Some(desk_ram::wire::Ask::Show(desk_ram::Show::Colours(c))) => Some(c[0][0][0]),
        _ => None,
    }
}

#[test]
fn legacy_settings_still_supply_the_newest_choice() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    settings::save(folder, &Settings::default()).unwrap();
    for pending in [false, true] {
        for waits in [false, true] {
            if pending { waiting_colour(folder, &engine); } else { pick(&engine, 60); }
            let mut s = settings::load(folder).unwrap();
            s.last.ram = Some(red(61));
            s.ram_waits = waits;
            settings::save(folder, &s).unwrap();
            assert_eq!(engine.settings().unwrap().last.ram, Some(red(61)));
            let before = ram_count(folder);
            engine.send_waiting();
            engine.send_waiting();
            assert_eq!(ram_count(folder), before + usize::from(waits));
            assert!(!settings::load(folder).unwrap().ram_waits);
            assert!(engine.put_back(&[LightId::Ram], Duration::ZERO, &|| false));
            assert_eq!(last_red(folder), Some(61));
            let saved = settings::load(folder).unwrap().last.ram.unwrap();
            assert_eq!(saved.effect, red(61).effect);
            assert_eq!(saved.brightness.unwrap_or(100), 100);
        }
    }
}

#[test]
fn recovery_read_after_lost_reply_never_sends_and_next_wake_sends_once() {
    use desk_control::live::Live;
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    settings::save(folder, &Settings::default()).unwrap();
    fs::write(folder.join("ram-fault.txt"), "lost").unwrap();
    assert!(matches!(pick(&engine, 80), Outcome::Failed(_)));
    fs::remove_file(folder.join("ram-fault.txt")).unwrap();
    let before = ram_count(folder);
    let live = Live::start(std::array::from_fn(|_| (Some(red(80)), settings::Setup::default())), |_| {});
    live.lights_page(true);
    thread::sleep(Duration::from_millis(800));
    live.finish();
    engine.send_waiting();
    assert_eq!(ram_count(folder), before);
    assert!(engine.put_back(&[LightId::Ram], Duration::ZERO, &|| false));
    assert_eq!(ram_count(folder), before + 1);
    assert_eq!(last_red(folder), Some(80));
}

#[test]
fn recovery_unlock_supersedes_off_before_the_helper_returns() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    settings::save(folder, &Settings::default()).unwrap();
    engine.edit_settings(|s| s.lock_off = true).unwrap();
    pick(&engine, 35);
    fs::write(folder.join("gone.txt"), "ram").unwrap();
    let before = ram_count(folder);
    engine.locked().unwrap();
    assert!(engine.settings().unwrap().ram_waits);
    engine.unlocked().unwrap();
    assert_eq!(ram_count(folder), before);
    fs::remove_file(folder.join("gone.txt")).unwrap();
    engine.send_waiting();
    engine.send_waiting();
    assert_eq!(ram_count(folder), before + 1);
    assert_eq!(last_red(folder), Some(35));
}

#[test]
fn a_lost_window_reply_supersedes_a_busy_sign_in_retry() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    waiting_colour(folder, &engine);
    let fault = folder.join("ram-fault.txt");
    fs::write(&fault, "busy").unwrap();
    let before = ram_count(folder);
    engine.put_back(&[LightId::Ram], Duration::from_secs(6), &|| {
        if fault.exists() {
            fs::write(&fault, "lost").unwrap();
            assert!(matches!(window_pick(&red(55)), Err(Error::Refused(_))));
            fs::remove_file(&fault).unwrap();
        }
        false
    });
    for _ in 0..10 { engine.send_waiting(); }
    assert_eq!(ram_count(folder), before + 1);
    let s = engine.settings().unwrap();
    assert!(!s.ram_waits);
    assert_eq!(s.last.ram.unwrap().effect, red(55).effect);
    assert!(engine.put_back(&[LightId::Ram], Duration::ZERO, &|| false));
    assert_eq!(last_red(folder), Some(55));
    assert_eq!(ram_count(folder), before + 2);
}

#[test]
fn the_wait_is_cleared_before_a_tray_or_window_send_even_if_the_answer_is_lost() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    for window in [false, true] {
        waiting_colour(folder, &engine);
        let (hold, at) = (folder.join("hold-send"), folder.join("at-send"));
        let _ = fs::remove_file(&at);
        fs::write(&hold, "").unwrap();
        fs::write(folder.join("ram-fault.txt"), "lost").unwrap();
        let before = ram_count(folder);
        let sender = thread::spawn(move || {
            if window { assert!(window_pick(&red(43)).is_err()); }
            else { Engine::new(None).send_waiting(); }
        });
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while !at.exists() && std::time::Instant::now() < end { thread::sleep(Duration::from_millis(5)); }
        let saved = settings::load(folder).unwrap();
        fs::remove_file(hold).unwrap();
        sender.join().unwrap();
        assert!(at.exists() && !saved.ram_waits);
        assert_eq!(saved.last.ram.unwrap().effect, red(if window {43} else {1}).effect);
        fs::remove_file(folder.join("ram-fault.txt")).unwrap();
        for _ in 0..10 { engine.send_waiting(); }
        assert_eq!(ram_count(folder), before + 1);
    }
}

#[test]
fn a_held_settings_file_blocks_the_timer_but_never_leaves_the_desk_dark() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    let hold = || fs::OpenOptions::new().read(true).share_mode(1).open(folder.join("settings.json")).unwrap();
    waiting_colour(folder, &engine);
    let before = ram_count(folder);
    let held = hold();
    engine.send_waiting();
    drop(held);
    assert_eq!(ram_count(folder), before);
    assert!(engine.settings().unwrap().ram_waits);
    engine.send_waiting();
    engine.send_waiting();
    assert_eq!(ram_count(folder), before + 1);
    engine.set_lights(&Look::all(red(20)));
    engine.edit_settings(|s| s.lock_off = true).unwrap();
    engine.locked().unwrap();
    let log = || fs::read_to_string(folder.join("sent.log")).unwrap();
    let start = log().len();
    let held = hold();
    assert!(engine.unlocked().is_err());
    drop(held);
    let sends = &log()[start..];
    for name in ["keyboard", "mousemat", "board", "ram"] {
        assert!(sends.contains(&format!(" {name} ")), "{name} stayed dark");
    }
    assert_eq!(last_red(folder), Some(20));
    engine.send_waiting();
    assert_eq!(last_red(folder), Some(20));
}

#[test]
fn unlock_only_restores_after_lock_switched_the_lights_off() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    settings::save(folder, &Settings::default()).unwrap();
    pick(&engine, 21);
    let before = ram_count(folder);
    for _ in 0..3 { engine.locked().unwrap(); engine.unlocked().unwrap(); }
    assert_eq!(ram_count(folder), before);
    fs::write(folder.join("ram-fault.txt"), "lost").unwrap();
    assert!(!engine.put_back(&[LightId::Ram], Duration::ZERO, &|| false));
    engine.unlocked().unwrap();
    assert_eq!(ram_count(folder), before + 1);
    fs::remove_file(folder.join("ram-fault.txt")).unwrap();
    engine.edit_settings(|s| s.lock_off = true).unwrap();
    engine.locked().unwrap();
    let before = ram_count(folder);
    engine.unlocked().unwrap();
    engine.restore(&LightId::ALL, Duration::ZERO, &|| false, true);
    assert_eq!(ram_count(folder), before + 1);
    assert_eq!(last_red(folder), Some(21));
}

#[test]
fn undo_of_an_unrelated_choice_keeps_the_current_flag_and_colour() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    let before = Settings::default().choices();
    waiting_colour(folder, &engine);
    engine.edit_settings(|s| s.put_back_choices(&before)).unwrap();
    let waiting = engine.settings().unwrap();
    assert!(waiting.ram_waits);
    assert_eq!(waiting.last.ram.unwrap().effect, red(1).effect);
    engine.send_waiting();
    let before = ram_count(folder);
    let mut snapshot = Settings::default();
    snapshot.ram_waits = true;
    engine.edit_settings(|s| s.put_back_choices(&snapshot)).unwrap();
    engine.send_waiting();
    assert_eq!(ram_count(folder), before);
}

#[test]
fn old_test_files_are_ignored_and_a_busy_colour_never_changes_on_disk() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    fs::write(folder.join("memory-delivery.json"), "{").unwrap();
    fs::write(folder.join("memory-delivery.stopped"), "").unwrap();
    waiting_colour(folder, &engine);
    let before = ram_count(folder);
    fs::write(folder.join("ram-fault.txt"), "busy").unwrap();
    for _ in 0..5 {
        engine.send_waiting();
        let s = settings::load(folder).unwrap();
        assert!(s.ram_waits && s.last.ram.unwrap().effect == red(1).effect);
    }
    fs::remove_file(folder.join("ram-fault.txt")).unwrap();
    engine.send_waiting();
    assert_eq!(ram_count(folder), before + 1);
    assert_eq!(last_red(folder), Some(1));
    assert_eq!(fs::read_to_string(folder.join("memory-delivery.json")).unwrap(), "{");
    assert!(folder.join("memory-delivery.stopped").exists());
}

#[test]
fn a_held_file_never_brings_an_older_colour_back() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    let file = folder.join("settings.json");
    for window in [true, false] {
        for share in [0, 1] {
            waiting_colour(folder, &engine);
            let before = ram_count(folder);
            let held = fs::OpenOptions::new().read(true).share_mode(share).open(&file).unwrap();
            if window { assert!(window_pick(&red(2)).is_err()); } else { let _ = pick(&engine, 2); }
            drop(held);
            engine.send_waiting();
            let saved = fs::metadata(&file).unwrap().modified().unwrap();
            engine.send_waiting();
            let s = settings::load(folder).unwrap();
            assert_eq!((last_red(folder), ram_count(folder) - before), (Some(2), 1));
            assert_eq!((s.last.ram.unwrap().effect, s.ram_waits), (red(2).effect, false));
            assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), saved);
        }
    }
}

// This test binary's child uses the parent's fake devices. It must never call begin(), which resets them.
#[test]
fn isolated_memory_worker() {
    let Ok(action) = std::env::var("ROCKER_TEST_MEMORY_ACTION") else { return };
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("desk-control-memory");
    desk_control::fake::start(&folder);
    assert!(desk_control::fake::on());
    let engine = Engine::new(None);
    match action.as_str() {
        "tray" => engine.send_waiting(),
        "panel" => {
            // The parent controls sharing. Signal only when this process can read the same file.
            let _settings = fs::File::open(folder.join("settings.json")).unwrap();
            fs::write(folder.join("panel-ready"), "").unwrap();
            let _ = window_pick(&red(31));
        }
        "window" => { let _ = window_pick(&red(43)); }
        _ => panic!("unknown fixture"),
    }
}

fn worker(action: &str) -> std::process::Child {
    use std::os::windows::process::CommandExt;
    if action == "panel" {
        let _ = fs::remove_file(desk_control::fake::folder().unwrap().join("panel-ready"));
    }
    std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "isolated_memory_worker", "--test-threads=1"])
        .env("ROCKER_TEST_MEMORY_ACTION", action)
        .creation_flags(0x0800_0000).spawn().unwrap()
}

fn wait_for_send(folder: &Path, child: &mut std::process::Child) {
    for (marker, seconds) in [("panel-ready", 30), ("at-send", 7)] {
        let start = std::time::Instant::now();
        while !folder.join(marker).exists() {
            if let Some(status) = child.try_wait().unwrap() { panic!("panel exited before {marker}: {status}"); }
            if start.elapsed() >= Duration::from_secs(seconds) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("no {marker} within {seconds} seconds");
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn two_processes_pick_while_held_and_a_restarted_tray_saves_only_the_later_one() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    waiting_colour(folder, &engine);
    let file = folder.join("settings.json");
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(&file).unwrap();
    let start = ram_count(folder);
    let _ = fs::remove_file(folder.join("at-send"));
    fs::write(folder.join("hold-send"), "").unwrap();
    let mut first = worker("panel");
    wait_for_send(folder, &mut first);
    let mut last = worker("window");
    thread::sleep(Duration::from_millis(350));
    fs::remove_file(folder.join("hold-send")).unwrap();
    assert!(first.wait().unwrap().success() && last.wait().unwrap().success());
    assert!(worker("tray").wait().unwrap().success());
    drop(held);
    assert!(worker("tray").wait().unwrap().success());
    let saved = fs::metadata(&file).unwrap().modified().unwrap();
    assert!(worker("tray").wait().unwrap().success());
    assert_eq!(ram_count(folder) - start, 2);
    assert_eq!(last_red(folder), Some(43));
    let s = settings::load(folder).unwrap();
    assert_eq!((s.last.ram.unwrap().effect, s.ram_waits), (red(43).effect, false));
    assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), saved);
    // Simulate a subsequent settings edit. An uncleared slot would put 43 back over it.
    settings::save(folder, &Settings::default()).unwrap();
    engine.send_waiting();
    assert!(engine.settings().unwrap().last.ram.is_none());
}

#[test]
fn a_killed_writer_leaves_a_whole_pick_and_no_automatic_repeat() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    waiting_colour(folder, &engine);
    let _ = fs::remove_file(folder.join("at-send"));
    fs::write(folder.join("hold-send"), "").unwrap();
    use std::os::windows::fs::OpenOptionsExt;
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(folder.join("settings.json")).unwrap();
    let mut child = worker("panel");
    wait_for_send(folder, &mut child);
    assert_eq!(engine.settings().unwrap().last.ram.unwrap().effect, red(1).effect);
    child.kill().unwrap();
    child.wait().unwrap();
    drop(held);
    fs::remove_file(folder.join("hold-send")).unwrap();
    let before = ram_count(folder);
    assert!(worker("tray").wait().unwrap().success());
    let saved = engine.settings().unwrap();
    assert_eq!((saved.last.ram.unwrap().effect, saved.ram_waits), (red(31).effect, false));
    assert_eq!(ram_count(folder), before);
    assert!(matches!(pick(&engine, 55), Outcome::Done(_)));
    assert_eq!(last_red(folder), Some(55));
}

#[test]
fn a_pick_that_cannot_take_delivery_replaces_the_waiting_one() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    waiting_colour(folder, &engine);
    let before = ram_count(folder);
    let hold = desk_control::session::Lock::take("ram-delivery").unwrap();
    assert!(worker("window").wait().unwrap().success());
    drop(hold);
    engine.send_waiting();
    engine.send_waiting();
    assert_eq!((last_red(folder), ram_count(folder) - before), (Some(43), 1));
}

#[test]
fn a_late_save_cannot_replace_a_newer_choice() {
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    waiting_colour(folder, &engine);
    let _ = fs::remove_file(folder.join("at-send"));
    fs::write(folder.join("hold-send"), "").unwrap();
    let mut older = worker("panel");
    wait_for_send(folder, &mut older);
    assert!(worker("window").wait().unwrap().success());
    fs::remove_file(folder.join("hold-send")).unwrap();
    assert!(older.wait().unwrap().success());
    engine.send_waiting();
    assert_eq!(last_red(folder), Some(43));
    assert!(matches!(pick(&engine, 69), Outcome::Done(_)));
    assert!(worker("tray").wait().unwrap().success());
    assert_eq!(last_red(folder), Some(69));
    assert_eq!(engine.settings().unwrap().last.ram.unwrap().effect, red(69).effect);
}

#[test]
fn every_memory_mode_survives_an_unsaved_pick() {
    use desk_control::look::{Direction, Effect, Speed};
    let (_turn, folder) = begin();
    let engine = Engine::new(None);
    let modes = [Effect::Off, Effect::Solid(Colour(0, 19, 255)), Effect::Spectrum].into_iter()
        .chain([Direction::Left, Direction::Right].into_iter().flat_map(|d| Speed::ALL.map(|s| Effect::Wave(d, s))));
    for effect in modes {
        let light = Light { effect, brightness: Some(79) };
        let hold = desk_control::session::Lock::take("ram-delivery").unwrap();
        thread::scope(|s| { s.spawn(|| assert!(window_pick(&light).is_err())); });
        drop(hold);
        fs::write(folder.join("game.txt"), "FC27.exe").unwrap();
        engine.send_waiting();
        fs::remove_file(folder.join("game.txt")).unwrap();
        let s = engine.settings().unwrap();
        assert_eq!((s.last.ram, s.ram_waits), (Some(light), true));
    }
}
