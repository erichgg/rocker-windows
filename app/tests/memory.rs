//! The mouse's own memory and the sign-in run, against the stand-in devices. Never a real one.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use desk_control::engine::{Engine, Outcome};
use desk_control::error::hex;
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
    for left in ["gone.txt", "ghub-running.txt", "ram-fault.txt", "game.txt"] {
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
