//! The lights' threads, against the stand-in devices. Never a real one.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, channel};
use std::thread::sleep;
use std::time::{Duration, Instant};

use desk_control::aura::Order;
use desk_control::live::{Event, Live, Shown};
use desk_control::error::Error;
use desk_control::look::{Colour, Direction, Effect, Light, LightId, Look, Speed};
use desk_control::session::{Parts, Session};
use desk_control::settings::Setup;
use desk_control::tune::Tune;

/// Both tests share the one set of stand-ins, so they run one after the other.
static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn folder() -> &'static PathBuf {
    static FOLDER: OnceLock<PathBuf> = OnceLock::new();
    FOLDER.get_or_init(|| {
        // Its own folder for each named run, so runs side by side never empty each other's stand-ins.
        let name = std::env::var("DESK_TEST_NAME").unwrap_or_default();
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("desk-control-live{name}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        desk_control::fake::start(&dir);
        dir
    })
}

fn begin(setup: Setup) -> (Live, Receiver<Event>) {
    let _ = fs::remove_file(folder().join("settings.json"));
    fs::write(folder().join("sent.log"), "").unwrap();
    let (tx, rx) = channel();
    let live = Live::start(std::array::from_fn(|_| (None, setup.clone())), move |e| drop(tx.send(e)));
    sleep(Duration::from_millis(300)); // each one opens its device and reads it once
    fs::write(folder().join("sent.log"), "").unwrap();
    (live, rx)
}

fn sent(device: &str) -> Vec<String> {
    let log = fs::read_to_string(folder().join("sent.log")).unwrap();
    log.lines().filter_map(|l| l.split_once(' ')?.1.strip_prefix(device)?.strip_prefix(' ').map(String::from)).collect()
}

fn settled(rx: &Receiver<Event>, n: usize) -> Vec<(LightId, Light, desk_control::live::Done)> {
    let mut out = Vec::new();
    while out.len() < n {
        if let Event::Settled { id, light, result } = rx.recv_timeout(Duration::from_secs(5)).expect("no answer") {
            out.push((id, light, result.unwrap()));
        }
    }
    out
}

/// Two hundred colours in about a second, to all three. Answers with the longest time between two of them.
fn drag(live: &Live) -> Duration {
    let (mut last, mut longest) = (Instant::now(), Duration::ZERO);
    for i in 1..=200u8 {
        longest = longest.max(last.elapsed());
        last = Instant::now();
        for id in LightId::ALL {
            assert!(live.set(id, &Light::solid(Colour(i, 0, 9))));
        }
        sleep(Duration::from_millis(4));
    }
    longest
}

/// One drag without a stop in it, and what each light said after.
///
/// Decision (29 December 2026): a light is checked once nothing new has come for 150 ms. On a busy PC this test itself was held
/// up for longer than that in the middle of a drag, so a light was checked on the colour it had then, and that was called wrong.
/// Such a drag isn't one drag, so it's done again from the start. So is one where a single send was held up: with one of a whole
/// second there's only time for a few. A light that's really that slow is slow every time, and that still fails.
fn whole_drag() -> (Live, Receiver<Event>, Vec<(LightId, Light, desk_control::live::Done)>) {
    let mut stops = Vec::new();
    while stops.len() < 10 {
        let (live, rx) = begin(Setup::default());
        let longest = drag(&live);
        let done = settled(&rx, 4);
        let send = done.iter().filter(|(id, ..)| *id != LightId::Ram).map(|(_, _, d)| d.worst).max().unwrap_or_default();
        if longest < Duration::from_millis(100) && send < Duration::from_millis(250) {
            return (live, rx, done);
        }
        stops.push((longest, send));
    }
    panic!("a light is too slow, or this PC is too busy. The longest stop and the longest send in each try: {stops:?}");
}

#[test]
fn dragging_sends_only_the_newest_colour_and_checks_once() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let (live, rx, mut done) = whole_drag();
    for (id, light, d) in &done {
        println!("{}: {} sends, typical {:?}, worst {:?}", id.name(), d.sends, d.typical, d.worst);
        assert_eq!(light.effect, Effect::Solid(Colour(200, 0, 9)));
        // The memory takes five a second at most.
        let least = if *id == LightId::Ram { 2 } else { 10 };
        assert!(d.sends > least && d.sends < 200, "{} sends", d.sends);
    }
    // Colours only ever go up, so an old one after a newer one would show as a step down.
    for (device, at, zone_every) in [("keyboard", 30, 1), ("mousemat", 30, 2)] {
        let writes: Vec<String> = sent(device).into_iter().filter(|w| w.get(14..18) == Some("0f02")).collect();
        let reds: Vec<u8> = writes.iter().map(|w| u8::from_str_radix(&w[at..at + 2], 16).unwrap()).collect();
        assert!(reds.is_sorted() && reds.last() == Some(&200), "{device}: {reds:?}");
        assert_eq!(writes.len() % zone_every, 0);
        let reads = sent(device).iter().filter(|w| w.get(14..18) == Some("0f82")).count();
        assert_eq!(reads, 1, "{device} was read more than once");
    }
    let board = sent("board");
    assert_eq!(board.iter().filter(|w| w.starts_with("ec35")).count(), 5, "direct mode is set once for each channel");
    assert!(board.last().unwrap().contains("c80009"));
    // With other programs on every core, a drag now and then takes longer than it should. One that's really slow always does.
    for _ in 0..3 {
        if done.iter().filter(|(id, ..)| *id != LightId::Ram).all(|(_, _, d)| d.typical < Duration::from_millis(50)) {
            break;
        }
        drag(&live);
        done = settled(&rx, 4);
    }
    for (id, _, d) in done.iter().filter(|(id, ..)| *id != LightId::Ram) {
        // Three frames. Alone they take 7, 14, and 19 ms, and up to twice that while the PC is busy with other work.
        assert!(d.typical < Duration::from_millis(50), "{} took {:?}", id.name(), d.typical);
    }
}

#[test]
fn one_light_missing_leaves_the_others_and_it_comes_back() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let (live, rx) = begin(Setup::default());
    fs::write(folder().join("gone.txt"), "mousemat").unwrap();
    while rx.try_recv().is_ok() {}
    LightId::ALL.into_iter().for_each(|id| assert!(live.set(id, &Light::solid(Colour(1, 2, 3)))));
    let (mut good, mut bad) = (0, String::new());
    while good < 3 || bad.is_empty() {
        match rx.recv_timeout(Duration::from_secs(5)).expect("no answer") {
            Event::Settled { result: Ok(_), .. } => good += 1,
            Event::Settled { id, result: Err(e), .. } => bad = format!("{} {e}", id.name()),
            _ => {}
        }
    }
    assert_eq!(bad, "mousemat mousemat not found; is it plugged in?");
    fs::remove_file(folder().join("gone.txt")).unwrap();
    live.set(LightId::Mousemat, &Light { effect: Effect::Solid(Colour(4, 5, 6)), brightness: Some(40) });
    let (id, light, _) = settled(&rx, 1).remove(0);
    assert_eq!((id, light.brightness), (LightId::Mousemat, Some(40)));
    assert!(!live.set(LightId::Mousemat, &Light { effect: Effect::Wave(Direction::Left, Speed::Normal), brightness: None }));
}

#[test]
fn the_picked_colour_is_kept_and_only_the_bytes_are_corrected() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let pick = Colour(0xC5, 0x40, 0x40);
    let (live, rx) = begin(Setup { tune: Tune { depth: 67, ..Tune::default() }, orders: vec![Order::Grb] });
    LightId::ALL.into_iter().for_each(|id| assert!(live.set(id, &Light::solid(pick))));
    assert!(settled(&rx, 4).iter().all(|(_, l, _)| l.effect == Effect::Solid(pick)));
    live.look_now();
    let shown = rx.iter().find_map(|e| match e {
        Event::State { id: LightId::Keyboard, state } => state.unwrap().light,
        _ => None,
    });
    assert_eq!(shown.unwrap().effect, Effect::Solid(pick));
    assert!(sent("keyboard").iter().any(|w| w.contains("900c0c")));
    let board: Vec<String> = sent("board").into_iter().filter(|w| w.starts_with("ec40")).collect();
    assert!(board[1].starts_with("ec4000") && board[1].contains("0c900c"), "GRB on the first header: {}", board[1]);
    assert!(board[7].starts_with("ec4001") && board[7].contains("900c0c"), "RGB on the second: {}", board[7]);
}

#[test]
fn a_look_has_a_place_for_every_light() {
    let light = Light::solid(Colour(1, 2, 3));
    assert!(LightId::ALL.iter().all(|&id| Look::all(light.clone()).get(id) == Some(&light)));
}

/// The memory's own answer to a colour, once the window has checked it.
fn memory_answer(live: &Live, rx: &Receiver<Event>, colour: Colour) -> Result<(), Error> {
    assert!(live.set(LightId::Ram, &Light::solid(colour)));
    loop {
        if let Event::Settled { id: LightId::Ram, result, .. } = rx.recv_timeout(Duration::from_secs(5)).expect("no answer") {
            return result.map(drop);
        }
    }
}

/// Make one thing go wrong for the memory, or put everything right again.
fn memory_fault(what: &str) {
    for file in ["ram-fault.txt", "gone.txt", "game.txt", "ram-first-helper.txt"] {
        let _ = fs::remove_file(folder().join(file));
    }
    match what {
        "" => {}
        "gone" => fs::write(folder().join("gone.txt"), "ram").unwrap(),
        "game" => fs::write(folder().join("game.txt"), "FC27.exe").unwrap(),
        "first helper" => fs::write(folder().join("ram-first-helper.txt"), "").unwrap(),
        fault => fs::write(folder().join("ram-fault.txt"), fault).unwrap(),
    }
}

/// How often the memory was read because he opened the page.
fn memory_looks() -> usize {
    fs::read_to_string(folder().join("sent.log")).unwrap().lines().filter(|l| *l == "ram-look").count()
}

/// The next thing the window hears about the memory while nothing is changing, once it's been asked to look again.
fn memory_state(live: &Live, rx: &Receiver<Event>) -> Result<Shown, Error> {
    sleep(Duration::from_millis(200));
    while rx.try_recv().is_ok() {}
    live.look_now();
    loop {
        if let Event::State { id: LightId::Ram, state } = rx.recv_timeout(Duration::from_secs(5)).expect("no answer") {
            return state;
        }
    }
}

const MEMORY_FAULTS: [&str; 9] = ["send", "read", "lost", "mismatch", "busy", "starting", "game", "gone", "first helper"];

/// The two rules, in the window: whatever goes wrong, and whether it was a colour or the page being opened, nothing goes to the
/// sticks until he asks, and then the same colour does go.
#[test]
fn the_memory_only_ever_gets_what_he_asked_for_and_always_gets_that() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    memory_fault("");
    let (live, rx) = begin(Setup::default());
    for (n, what) in MEMORY_FAULTS.into_iter().enumerate() {
        for opening in [false, true] {
            let case = format!("{what}, {}", if opening { "opening the page" } else { "a colour" });
            let colour = Colour(1 + n as u8, 2, opening as u8);
            assert_eq!(memory_answer(&live, &rx, colour), Ok(()), "{case}");
            let mut expected = sent("ram").len();
            memory_fault(what);
            if opening {
                live.lights_page(true);
                sleep(Duration::from_millis(200));
            } else {
                let answer = memory_answer(&live, &rx, colour);
                assert_eq!(answer.is_ok(), what == "first helper", "{case}: {answer:?}");
                // Only these three stop it before the helper has the colour.
                expected += !matches!(what, "busy" | "starting" | "gone") as usize;
            }
            memory_state(&live, &rx).ok();
            assert_eq!(sent("ram").len(), expected, "{case}: sent by itself while it lasted");
            // It's all right again, and he comes and goes.
            memory_fault("");
            memory_state(&live, &rx).ok();
            live.pause(true);
            live.pause(false);
            live.lights_page(false);
            live.lights_page(true);
            let state = memory_state(&live, &rx);
            assert!(state.is_ok(), "{case}: {state:?}");
            assert_eq!(sent("ram").len(), expected, "{case}: sent by itself afterwards");
            assert_eq!(memory_answer(&live, &rx, colour), Ok(()), "{case}");
            assert_eq!(sent("ram").len(), expected + 1, "{case}: he asked for the same colour, and it wasn't sent");
            live.lights_page(false);
        }
    }
    live.finish();
}

#[test]
fn the_memory_is_read_once_each_time_he_opens_the_page() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    memory_fault("");
    let (live, rx) = begin(Setup::default());
    assert_eq!(memory_answer(&live, &rx, Colour(7, 7, 7)), Ok(()));
    // Longer than the time between two looks at the other lights.
    let a_while = || sleep(Duration::from_millis(3400));
    a_while();
    assert_eq!(memory_looks(), 0, "the page isn't open");
    live.lights_page(true);
    a_while();
    assert_eq!(memory_looks(), 1, "read again by the clock");
    live.pause(true);
    live.pause(false);
    memory_state(&live, &rx).unwrap();
    assert_eq!(memory_looks(), 1, "covering the window isn't leaving the page");
    // A game holds it back, and it's still read when the game closes, if the page is still open.
    memory_fault("game");
    live.lights_page(true);
    assert!(matches!(memory_state(&live, &rx), Err(Error::Waiting(_))));
    assert_eq!(memory_looks(), 1);
    memory_fault("");
    memory_state(&live, &rx).unwrap();
    assert_eq!(memory_looks(), 2);
    memory_fault("game");
    live.lights_page(true);
    assert!(memory_state(&live, &rx).is_err());
    live.lights_page(false);
    memory_fault("");
    memory_state(&live, &rx).unwrap();
    assert_eq!(memory_looks(), 2, "he'd left the page");
    live.finish();
}

#[test]
fn the_window_says_what_it_knows_about_the_memory() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    memory_fault("");
    let (live, rx) = begin(Setup::default());
    let (mine, setup) = (Light::solid(Colour(8, 8, 8)), Setup::default());
    let said = |s: Shown| (s.light, s.note);
    assert_eq!(memory_answer(&live, &rx, Colour(8, 8, 8)), Ok(()));
    let given = memory_state(&live, &rx).unwrap().light.unwrap();
    assert_eq!(given.effect, mine.effect);
    live.lights_page(true);
    assert_eq!(said(memory_state(&live, &rx).unwrap()), (Some(given.clone()), None));
    // A refusal to look has the same display as the board. Real errors stay errors.
    for what in ["first helper", "unaddressed", "read", "busy", "starting"] {
        memory_fault(what);
        live.lights_page(true);
        for _ in 0..2 {
            let state = memory_state(&live, &rx);
            if matches!(what, "first helper" | "unaddressed") {
                assert_eq!(said(state.unwrap()), (Some(given.clone()), None));
            } else { assert!(state.is_err(), "{what}: {state:?}"); }
        }
    }
    // A failed colour stays failed until he asks for a look. The helper going away and coming back isn't him asking.
    memory_fault("lost");
    assert!(memory_answer(&live, &rx, Colour(6, 6, 6)).is_err());
    memory_fault("");
    assert!(matches!(memory_state(&live, &rx), Err(Error::Refused(_))));
    memory_fault("gone");
    assert!(matches!(memory_state(&live, &rx), Err(Error::NotFound(_))));
    memory_fault("");
    assert!(matches!(memory_state(&live, &rx), Err(Error::Refused(_))));
    // He presses Check again. The helper has returned and the colour did get there.
    live.lights_page(true);
    assert_eq!(memory_state(&live, &rx).unwrap().light.unwrap().effect, Effect::Solid(Colour(6, 6, 6)));
    // Another program changed them. He sees that, and nothing is sent.
    let before = sent("ram").len();
    let mut other = Session::open(LightId::Ram, &[]).unwrap();
    other.send(&Light::solid(Colour(0, 0, 90)), Parts::BOTH, &setup).unwrap();
    live.lights_page(true);
    assert_eq!(memory_state(&live, &rx).unwrap().light.unwrap().effect, Effect::Solid(Colour(0, 0, 90)));
    assert_eq!(sent("ram").len(), before + 1, "only the other program's");
    live.finish();
}

/// The helper he has can't look, so the page asks it the way it knows. Another program's colour shows on opening, and within half a
/// minute on a page that stays open. Nothing is ever sent for it, and a page nobody can see asks nothing.
#[test]
fn another_programs_colour_shows_with_the_first_helper_too() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    memory_fault("first helper");
    let (live, rx) = begin(Setup::default());
    let checks = || fs::read_to_string(folder().join("sent.log")).unwrap().lines().filter(|l| *l == "ram-check").count();
    assert_eq!(memory_answer(&live, &rx, Colour(8, 1, 1)), Ok(()));
    let setup = Setup::default();
    let mut other = Session::open(LightId::Ram, &[]).unwrap();
    other.send(&Light::solid(Colour(0, 0, 90)), Parts::BOTH, &setup).unwrap();
    let (before, asked) = (sent("ram").len(), checks());
    live.lights_page(true);
    let shows = |live: &Live| memory_state(live, &rx).unwrap().light.map(|l| l.effect);
    assert_eq!(shows(&live), Some(Effect::Solid(Colour(0, 0, 90))));
    assert_eq!(checks(), asked + 1);
    // Another colour while the page stays open. The next read isn't due yet.
    other.send(&Light::solid(Colour(0, 90, 0)), Parts::BOTH, &setup).unwrap();
    assert_eq!(shows(&live), Some(Effect::Solid(Colour(0, 0, 90))), "read again right away");
    assert_eq!(checks(), asked + 1);
    live.pause(true);
    sleep(Duration::from_secs(31));
    assert_eq!(checks(), asked + 1, "read while nobody could see it");
    live.pause(false);
    assert_eq!(shows(&live), Some(Effect::Solid(Colour(0, 90, 0))));
    assert_eq!((checks(), sent("ram").len()), (asked + 2, before + 1), "one read, and only the other program's colour sent");
    live.finish();
    memory_fault("");
}

#[test]
fn a_busy_memory_helper_is_asked_once_more_and_a_missing_one_says_so() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let (live, rx) = begin(Setup::default());
    let (fault, gone) = (folder().join("ram-fault.txt"), folder().join("gone.txt"));
    assert_eq!(memory_answer(&live, &rx, Colour(1, 1, 1)), Ok(()));
    let before = sent("ram").len();
    fs::write(&fault, "busy").unwrap();
    assert!(matches!(memory_answer(&live, &rx, Colour(2, 2, 2)), Err(Error::RamBusy(_))));
    fs::remove_file(&fault).unwrap();
    let busy = fs::read_to_string(folder().join("sent.log")).unwrap().matches("ram-busy").count();
    assert_eq!((busy, sent("ram").len()), (2, before));
    fs::write(folder().join("game.txt"), "FC27.exe").unwrap();
    assert!(matches!(memory_answer(&live, &rx, Colour(2, 2, 2)), Err(Error::Waiting(_))));
    fs::remove_file(folder().join("game.txt")).unwrap();
    assert_eq!(sent("ram").len(), before + 1, "a running game was asked about twice");
    fs::write(&gone, "ram").unwrap();
    let answer = memory_answer(&live, &rx, Colour(3, 3, 3));
    fs::remove_file(&gone).unwrap();
    assert!(matches!(&answer, Err(Error::NotFound(why)) if why.contains("isn't installed")), "{answer:?}");
    assert_eq!(memory_answer(&live, &rx, Colour(3, 3, 3)), Ok(()), "it's found again");
    live.finish();
}

#[test]
fn failing_memory_still_gets_five_colours_a_second_at_most() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let (live, rx) = begin(Setup::default());
    assert_eq!(memory_answer(&live, &rx, Colour(1, 1, 1)), Ok(()));
    fs::write(folder().join("ram-fault.txt"), "send").unwrap();
    for i in 1..=200u8 {
        live.set(LightId::Ram, &Light::solid(Colour(i, 0, 9)));
        sleep(Duration::from_millis(4));
    }
    assert!(memory_answer(&live, &rx, Colour(5, 5, 5)).is_err());
    fs::remove_file(folder().join("ram-fault.txt")).unwrap();
    live.finish();
    let log = fs::read_to_string(folder().join("sent.log")).unwrap();
    let at: Vec<u64> = log.lines().filter(|l| l.contains(" ram ")).map(|l| l.split_once(' ').unwrap().0.parse().unwrap()).collect();
    assert!(at.len() >= 3 && at.windows(2).all(|two| two[1] - two[0] >= 195), "sent at {at:?}");
}

#[test]
fn the_keyboard_still_gets_its_one_more_try() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let (live, rx) = begin(Setup::default());
    let setup = Setup::default();
    // Another program has to change it in the moment between the colour and the check, so on a busy PC it can take a few goes.
    let again = (0..20u8).any(|n| {
        let (ours, other) = (Light::solid(Colour(n + 1, 0, 0)), Light::solid(Colour(0, 0, n + 1)));
        let mut second = Session::open(LightId::Keyboard, &desk_control::hid::enumerate()).unwrap();
        let before = sent("keyboard").len();
        live.set(LightId::Keyboard, &ours);
        while sent("keyboard").len() == before {
            sleep(Duration::from_millis(1));
        }
        second.send(&other, Parts::BOTH, &setup).unwrap();
        settled(&rx, 1);
        second.mismatch(&ours, &setup).unwrap().is_none()
    });
    assert!(again, "it was never put back");
    live.finish();
}

#[test]
fn delivery_busy_is_pending_until_confirmed() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    memory_fault("busy");
    let (live, rx) = begin(Setup::default());
    let result = memory_answer(&live, &rx, Colour(9, 2, 3));
    memory_fault("");
    let state = memory_state(&live, &rx);
    live.finish();
    assert!(matches!(result, Err(Error::RamBusy(_))));
    assert!(matches!(state, Err(Error::RamBusy(_))), "{state:?}");
    assert!(sent("ram").is_empty());
}

#[test]
fn delivery_lost_reply_then_removal_never_waits_for_reinstall() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    memory_fault("lost-gone");
    let (live, rx) = begin(Setup::default());
    let result = memory_answer(&live, &rx, Colour(7, 2, 3));
    live.finish();
    memory_fault("");
    desk_control::engine::Engine::new(None).send_waiting();
    assert_eq!(sent("ram").len(), 1);
    assert!(matches!(result, Err(Error::Refused(_))), "{result:?}");
}

#[test]
fn delivery_every_opening_gets_its_own_look() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    memory_fault("");
    let (live, rx) = begin(Setup::default());
    let (hold, at) = (folder().join("hold-look"), folder().join("at-look"));
    let _ = fs::remove_file(&at);
    fs::write(&hold, "").unwrap();
    live.lights_page(true);
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while !at.exists() && std::time::Instant::now() < end { sleep(Duration::from_millis(5)); }
    live.lights_page(false);
    live.lights_page(true);
    fs::remove_file(hold).unwrap();
    assert!(at.exists());
    let _ = memory_state(&live, &rx);
    live.finish();
    assert_eq!(memory_looks(), 2);
    assert!(sent("ram").is_empty());
}

#[test]
fn a_waiting_colour_does_not_cover_a_successful_look() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    for still_busy in [true, false] {
        memory_fault("");
        let (live, rx) = begin(Setup::default());
        memory_answer(&live, &rx, Colour(5, 5, 5)).unwrap();
        memory_fault("busy");
        assert!(matches!(memory_answer(&live, &rx, Colour(9, 2, 3)), Err(Error::RamBusy(_))));
        if !still_busy { memory_fault(""); }
        live.lights_page(true);
        for _ in 0..2 {
            let seen = memory_state(&live, &rx);
            if still_busy { assert!(matches!(seen, Err(Error::RamBusy(_)))); }
            else { assert_eq!(seen.unwrap().light.unwrap().effect, Effect::Solid(Colour(5, 5, 5))); }
        }
        live.finish();
        assert_eq!(sent("ram").len(), 1);
    }
    memory_fault("");
}


#[test]
fn first_helper_refuses_only_the_look_and_a_pick_still_goes_once() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    memory_fault("first helper");
    let (live, rx) = begin(Setup::default());
    memory_answer(&live, &rx, Colour(5, 5, 5)).unwrap();
    live.finish();
    // Superseded (29 December 2026): the page showed no colour here. It's read in the way that helper can answer, so it shows the sticks' own.
    let (live, rx) = begin(Setup::default());
    live.lights_page(true);
    assert_eq!(memory_state(&live, &rx).unwrap().light.unwrap().effect, Effect::Solid(Colour(5, 5, 5)));
    assert!(sent("ram").is_empty());
    memory_answer(&live, &rx, Colour(2, 3, 4)).unwrap();
    live.finish();
    memory_fault("");
    assert_eq!(sent("ram").len(), 1);
}

#[test]
fn the_open_page_recovers_once_and_never_sends_on_its_own() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    for what in ["game", "gone", "busy"] {
        memory_fault("");
        let (live, rx) = begin(Setup::default());
        memory_answer(&live, &rx, Colour(5, 2, 3)).unwrap();
        live.lights_page(true);
        memory_state(&live, &rx).unwrap();
        memory_fault(what);
        assert!(memory_answer(&live, &rx, Colour(9, 2, 3)).is_err());
        // The stand-in logs Show before the game can refuse it. Count from the end of that pick.
        let requests = sent("ram").len();
        assert!(memory_state(&live, &rx).is_err());
        memory_fault("");
        if what != "busy" {
            assert_eq!(memory_state(&live, &rx).unwrap().light.unwrap().effect, Effect::Solid(Colour(5, 2, 3)));
        }
        assert_eq!(sent("ram").len(), requests);
        let before = memory_looks();
        desk_control::engine::Engine::new(None).send_waiting();
        for _ in 0..2 {
            assert_eq!(memory_state(&live, &rx).unwrap().light.unwrap().effect, Effect::Solid(Colour(9, 2, 3)));
        }
        assert_eq!(memory_looks(), before + 1);
        assert_eq!(sent("ram").len(), requests + 1);
        live.lights_page(false);
        memory_fault("game");
        assert!(memory_answer(&live, &rx, Colour(8, 2, 3)).is_err());
        memory_fault("");
        desk_control::engine::Engine::new(None).send_waiting();
        let _ = memory_state(&live, &rx);
        assert_eq!(memory_looks(), before + 1, "closed page");
        live.finish();
    }
}

/// On an open page where the sticks can't be asked, an error would keep him from picking for good. The page says the same in a note,
/// and shows no colour.
fn says_it_failed(state: &Result<Shown, Error>) -> bool {
    matches!(state, Ok(Shown { light: None, note: Some(note), .. }) if note == "the last colour may not have reached the sticks")
}

/// With the first helper: `what` goes wrong while (11, 2, 3) is sent, and `then` is what the page may say after, here and in another window.
fn after_a_failed_colour(what: &str, unread: bool, then: impl Fn(&Result<Shown, Error>) -> bool) {
    memory_fault("");
    let (live, rx) = begin(Setup::default());
    memory_answer(&live, &rx, Colour(5, 5, 5)).unwrap();
    memory_fault(what);
    assert!(memory_answer(&live, &rx, Colour(11, 2, 3)).is_err());
    memory_fault("first helper");
    if unread { fs::write(folder().join("ram-fault.txt"), "read").unwrap(); }
    live.lights_page(true);
    for _ in 0..3 {
        let state = memory_state(&live, &rx);
        assert!(then(&state), "{what}, unread {unread}: {state:?}");
    }
    live.finish();
    // Another window only has the settings file to go by, until its page is open.
    let (tx, rx) = channel();
    let last = desk_control::settings::load(folder()).unwrap().last;
    let again = Live::start(LightId::ALL.map(|id| (last.get(id).cloned(), Setup::default())), move |e| drop(tx.send(e)));
    for open in [false, true] {
        if open { again.lights_page(true); }
        let state = memory_state(&again, &rx);
        assert!(if open { then(&state) } else { matches!(state, Err(Error::Refused(_))) }, "{what}, unread {unread}, {open}: {state:?}");
    }
    again.finish();
    memory_fault("");
}

/// Superseded (29 December 2026): the first helper couldn't be asked at all, so a colour that got there kept its error. It's read now.
#[test]
fn a_failed_colour_shows_as_set_only_when_the_sticks_say_so() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let shows = |colour| move |state: &Result<Shown, Error>| {
        matches!(state, Ok(Shown { light: Some(l), .. }) if l.effect == Effect::Solid(colour))
    };
    // Nobody can read them, so nobody says it worked, whether it got there or not.
    after_a_failed_colour("lost", true, says_it_failed);
    after_a_failed_colour("send", true, says_it_failed);
    // It never got there. The page shows the colour from before, which the sticks still have.
    after_a_failed_colour("send", false, shows(Colour(5, 5, 5)));
    // Only the answer was lost, and the colour is on them.
    after_a_failed_colour("lost", false, shows(Colour(11, 2, 3)));
}

#[test]
fn an_unopened_page_does_not_wait_for_the_settings_file_to_close() {
    use std::os::windows::fs::OpenOptionsExt;
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    memory_fault("");
    let (live, rx) = begin(Setup::default());
    desk_control::settings::save(folder(), &Default::default()).unwrap();
    let held = fs::OpenOptions::new().read(true).share_mode(0).open(folder().join("settings.json")).unwrap();
    let start = std::time::Instant::now();
    memory_state(&live, &rx).unwrap();
    live.finish();
    let elapsed = start.elapsed();
    drop(held);
    assert!(elapsed < Duration::from_secs(1), "closing took {elapsed:?}");
}

#[test]
fn a_memory_pick_waits_for_another_copy_and_goes_once() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    memory_fault("");
    for name in ["ram", "ram-delivery"] {
        let (live, rx) = begin(Setup::default());
        let held = desk_control::session::Lock::take(name).unwrap();
        let pick = Colour(9, 2, 3);
        assert!(live.set(LightId::Ram, &Light::solid(pick)));
        sleep(Duration::from_secs(3));
        drop(held);
        let (id, light, _) = settled(&rx, 1).remove(0);
        assert_eq!((id, light.effect), (LightId::Ram, Effect::Solid(pick)), "{name}");
        assert_eq!(sent("ram").len(), 1, "{name} needed the tray");
        desk_control::engine::Engine::new(None).send_waiting();
        assert_eq!(sent("ram").len(), 1, "{name} sent twice");
        live.finish();
    }
}

#[test]
fn a_memory_page_opened_while_busy_gets_one_look_when_ready() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    for fault in ["busy", "starting"] {
        memory_fault("");
        let (live, rx) = begin(Setup::default());
        let pick = Colour(5, 2, 3);
        memory_answer(&live, &rx, pick).unwrap();
        memory_fault(fault);
        live.lights_page(true);
        let during = memory_state(&live, &rx);
        memory_fault("");
        assert!(matches!(during, Err(Error::RamBusy(_))), "{fault}: {during:?}");
        assert_eq!(memory_looks(), 0);
        for _ in 0..2 {
            assert_eq!(memory_state(&live, &rx).unwrap().light.unwrap().effect, Effect::Solid(pick));
        }
        assert_eq!(memory_looks(), 1, "{fault}");
        assert_eq!(sent("ram").len(), 1, "{fault}");
        live.finish();
    }
}

#[test]
fn a_memory_save_finished_by_the_tray_clears_the_page_error_without_resending() {
    use std::os::windows::fs::OpenOptionsExt;
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    memory_fault("");
    let (live, rx) = begin(Setup::default());
    memory_answer(&live, &rx, Colour(5, 2, 3)).unwrap();
    live.lights_page(true);
    memory_state(&live, &rx).unwrap();
    // Let the tray finish before the page can see the pending save, even on a slow PC.
    live.pause(true);
    let before = memory_looks();
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(folder().join("settings.json")).unwrap();
    let pick = Colour(9, 2, 3);
    let result = memory_answer(&live, &rx, pick);
    drop(held);
    assert!(matches!(result, Err(Error::Settings(_))), "{result:?}");
    assert_eq!(sent("ram").len(), 2);
    desk_control::engine::Engine::new(None).send_waiting();
    let saved = desk_control::settings::load(folder()).unwrap();
    assert_eq!(saved.last.ram.unwrap().effect, Effect::Solid(pick));
    assert!(!saved.ram_waits);
    live.pause(false);
    for _ in 0..2 {
        assert_eq!(memory_state(&live, &rx).unwrap().light.unwrap().effect, Effect::Solid(pick));
    }
    assert_eq!(memory_looks(), before + 1);
    assert_eq!(sent("ram").len(), 2, "the tray sent the second pick again");
    live.finish();
}

#[test]
fn a_colour_that_failed_keeps_its_own_error_when_the_save_fails_too() {
    use std::os::windows::fs::OpenOptionsExt;
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    // The second helper can't read the sticks yet, so a look falls back to the last choice, which never reached them.
    for then in ["", "unaddressed"] {
        memory_fault("");
        let (live, rx) = begin(Setup::default());
        memory_answer(&live, &rx, Colour(5, 2, 3)).unwrap();
        live.lights_page(true);
        memory_state(&live, &rx).unwrap();
        live.pause(true);
        memory_fault("send");
        let held = fs::OpenOptions::new().read(true).share_mode(1).open(folder().join("settings.json")).unwrap();
        let pick = Colour(9, 2, 3);
        let result = memory_answer(&live, &rx, pick);
        drop(held);
        memory_fault(then);
        assert!(matches!(result, Err(Error::Refused(_))), "{then}: {result:?}");
        let (looks, requests) = (memory_looks(), sent("ram").len());
        desk_control::engine::Engine::new(None).send_waiting();
        let saved = desk_control::settings::load(folder()).unwrap();
        assert_eq!(saved.last.ram.unwrap().effect, Effect::Solid(pick));
        assert!(!saved.ram_waits);
        live.pause(false);
        for _ in 0..2 {
            let state = memory_state(&live, &rx);
            assert!(matches!(state, Err(Error::Refused(_))), "{then}: {state:?}");
        }
        assert_eq!((memory_looks(), sent("ram").len()), (looks, requests), "{then}");
        live.finish();
    }
    memory_fault("");
}

/// Whether this is the last colour the sticks took, from the stand-in's own record. They keep it while the helper is gone too, and an
/// answer from before it went can still be on its way then.
fn on_the_sticks(red: u8) -> bool {
    let last = fs::read(folder().join("ram-show.bin")).ok().and_then(|bytes| desk_ram::wire::Ask::read(&bytes));
    last == Some(desk_ram::wire::Ask::Show(desk_ram::Show::solid([red, 2, 3])))
}

/// The page is open and refreshes by itself all the time, while a colour, its save, and the tray's turn come in every order.
/// Whatever the order: a colour the sticks refused is never shown as one that worked, and its error stays until he does something.
#[test]
fn a_refused_colour_keeps_its_error_in_every_order_of_save_send_and_refresh() {
    use std::os::windows::fs::OpenOptionsExt;
    use std::sync::{Arc, atomic::{AtomicBool, Ordering::SeqCst}};
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let (old, pick, next) = (5, 9, 12);
    // Three it refused or lost, and two that never went, so the tray sends them later.
    let faults = ["send", "lost", "mismatch", "busy", "game"];
    // What the tray's own try does, and whether the sticks can be read after all that.
    let orders: [&[&str]; 7] = [&["free", "tray"], &["tray", "free", "tray"], &["free", "other", "tray"], &["free", "gone", "back", "tray"],
        &["free", "tray", "gone", "back"], &["pause", "free", "tray", "resume"], &["free", "tray", "tray", "other"]];
    let mut cases = 0;
    for fault in faults {
        for (n, order) in orders.iter().enumerate() {
            for (held, tray, readable) in [(true, "", true), (true, "", false), (true, "send", true), (true, "send", false), (false, "", false), (false, "send", false)] {
                let went = !matches!(fault, "busy" | "game");
                // Nothing is left for the tray to send, so its fault can't matter.
                if went && tray == "send" { continue; }
                // Two orders are enough where nothing holds the file.
                if !held && n > 1 { continue; }
                let case = format!("{fault}, {order:?}, file held {held}, tray {tray:?}, readable {readable}");
                memory_fault("");
                let (live, rx) = begin(Setup::default());
                let live = Arc::new(live);
                memory_answer(&live, &rx, Colour(old, 2, 3)).unwrap();
                live.lights_page(true);
                memory_state(&live, &rx).unwrap();
                let stop = Arc::new(AtomicBool::new(false));
                let refresh = { let (live, stop) = (live.clone(), stop.clone()); std::thread::spawn(move || while !stop.load(SeqCst) { live.look_now(); sleep(Duration::from_millis(3)); }) };
                let file = held.then(|| fs::OpenOptions::new().read(true).share_mode(1).open(folder().join("settings.json")).unwrap());
                memory_fault(fault);
                assert!(live.set(LightId::Ram, &Light::solid(Colour(pick, 2, 3))), "{case}");
                let after = if readable { "" } else { "unaddressed" };
                let mut refused = went;
                // Everything it says from here on. A state from before the pick was checked doesn't count.
                let mut said = |until: Duration, refused: bool, at: &str| {
                    let end = Instant::now() + until;
                    let mut answered = at != "pick";
                    while let Some(left) = end.checked_duration_since(Instant::now()).filter(|_| at != "pick" || !answered) {
                        match rx.recv_timeout(left) {
                            Ok(Event::Settled { id: LightId::Ram, result, .. }) => { assert!(result.is_err(), "{case}, {at}"); answered = true; }
                            Ok(Event::State { id: LightId::Ram, state }) if answered => {
                                if refused { assert!(state.is_err(), "{case}, {at}: the error went, {state:?}"); }
                                let shows = state.is_ok_and(|s| s.light.is_some_and(|l| l.effect == Effect::Solid(Colour(pick, 2, 3))));
                                assert!(!shows || on_the_sticks(pick), "{case}, {at}: shown as one that worked");
                            }
                            Ok(_) => {}
                            Err(_) => break,
                        }
                    }
                    assert!(answered, "{case}, {at}: no answer");
                };
                said(Duration::from_secs(12), refused, "pick");
                memory_fault(after);
                said(Duration::from_millis(30), refused, "after the pick");
                let mut file = file;
                for step in *order {
                    match *step {
                        "free" => drop(file.take()),
                        "tray" => {
                            // With the file still held, its turn takes two seconds and saves nothing.
                            if tray == "send" { memory_fault("send"); }
                            let requests = sent("ram").len();
                            desk_control::engine::Engine::new(None).send_waiting();
                            assert!(!went || sent("ram").len() == requests, "{case}: the tray sent it again");
                            // The tray was refused, so from now on that's what he's told.
                            if !went && file.is_none() && tray == "send" { refused = true; }
                            memory_fault(after);
                            // What was on its way from before the tray's turn may still come.
                            if !went { while rx.try_recv().is_ok() {} sleep(Duration::from_millis(40)); while rx.try_recv().is_ok() {} }
                        }
                        // Something else is saved, and the file still has what it had for the memory.
                        "other" => { let mut s = desk_control::settings::load(folder()).unwrap(); s.lock_off ^= true; desk_control::settings::save(folder(), &s).unwrap(); live.told(LightId::Ram, Light::solid(Colour(old, 2, 3))); }
                        "gone" => memory_fault("gone"),
                        "back" => memory_fault(after),
                        "pause" => live.pause(true),
                        "resume" => live.pause(false),
                        _ => unreachable!(),
                    }
                    said(Duration::from_millis(30), refused, step);
                }
                // The tray also tells the page that the file has changed.
                live.told(LightId::Ram, Light::solid(Colour(pick, 2, 3)));
                said(Duration::from_millis(30), refused, "told");
                drop(file);
                // He asks for a new look. Only a look that can see the sticks takes the error away, and then it says what's on them.
                live.lights_page(true);
                sleep(Duration::from_millis(40));
                while rx.try_recv().is_ok() {}
                // On a busy PC a look from before he asked can still be on its way. Until the new one has come, only the error is right.
                let (asked, mut early) = (Instant::now(), 0);
                let state = loop {
                    let state = memory_state(&live, &rx);
                    if state.is_ok() || asked.elapsed() > Duration::from_secs(3) { break state; }
                    early += 1;
                };
                if early > 0 { println!("{case}: {early} answers before the new look, {:?}", asked.elapsed()); }
                // The sticks can't say, so it's still not shown as one that worked. But he can pick, which an error keeps him from.
                let noted = |s: &Result<Shown, Error>| s.as_ref().is_ok_and(|s| s.light.is_none() && s.note.is_some());
                if refused && !readable {
                    assert!(noted(&state), "{case}, asked again: {state:?}");
                    let later = memory_state(&live, &rx);
                    assert!(noted(&later), "{case}, refreshed after that: {later:?}");
                }
                // The tray sent it and it was read back the same, which is known without a new look.
                else if !readable && !went && tray.is_empty() {
                    let light = state.as_ref().ok().and_then(|s| s.light.as_ref());
                    assert!(light.is_some_and(|l| l.effect == Effect::Solid(Colour(pick, 2, 3))), "{case}, asked again: {state:?}");
                }
                else if let Ok(Shown { light: Some(l), .. }) = &state {
                    assert!(l.effect != Effect::Solid(Colour(pick, 2, 3)) || on_the_sticks(pick), "{case}, asked again: {state:?}");
                }
                if readable { assert!(state.is_ok(), "{case}, asked again: {state:?}"); }
                // And what he picks next is his answer from then on.
                memory_fault("");
                assert_eq!(memory_answer(&live, &rx, Colour(next, 2, 3)), Ok(()), "{case}");
                let state = memory_state(&live, &rx).unwrap().light.unwrap().effect;
                assert_eq!(state, Effect::Solid(Colour(next, 2, 3)), "{case}");
                stop.store(true, SeqCst);
                refresh.join().unwrap();
                live.finish();
                cases += 1;
            }
        }
    }
    println!("{cases} orders");
    assert_eq!(cases, 3 * (7 * 2 + 2) + 2 * (7 * 4 + 2 * 2));
}

/// The tray gives them his colour again after a sleep. The file doesn't change, so only the delivery itself says how that went.
#[test]
fn the_same_colour_refused_when_the_tray_sends_it_again_is_not_shown_as_one_that_worked() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    memory_fault("");
    let (live, rx) = begin(Setup::default());
    live.lights_page(true);
    memory_answer(&live, &rx, Colour(9, 2, 3)).unwrap();
    let tray = desk_control::engine::Engine::new(None);
    let again = || drop(tray.set_lights(&desk_control::look::Look { ram: Some(Light::solid(Colour(9, 2, 3))), ..Default::default() }));
    let news = || {
        sleep(Duration::from_millis(40));
        while rx.try_recv().is_ok() {}
        live.look_now();
        memory_state(&live, &rx)
    };
    for fault in ["send", "lost", "mismatch"] {
        let state = news();
        assert!(matches!(&state, Ok(Shown { light: Some(l), .. }) if l.effect == Effect::Solid(Colour(9, 2, 3))), "before {fault}: {state:?}");
        memory_fault(fault);
        again();
        memory_fault("");
        for _ in 0..3 { let state = news(); assert!(state.is_err(), "{fault}: {state:?}"); }
        // Sent once more and read back the same, so now it did work.
        again();
    }
    assert!(news().is_ok());
    live.finish();
}

/// The same by the page's own clock, every three seconds, with nothing else to wake it.
#[test]
fn a_refused_colour_keeps_its_error_when_only_the_clock_refreshes_the_page() {
    use std::os::windows::fs::OpenOptionsExt;
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    for after in ["", "unaddressed"] {
        memory_fault("");
        let (live, rx) = begin(Setup::default());
        memory_answer(&live, &rx, Colour(5, 2, 3)).unwrap();
        live.lights_page(true);
        memory_state(&live, &rx).unwrap();
        memory_fault("send");
        let held = fs::OpenOptions::new().read(true).share_mode(1).open(folder().join("settings.json")).unwrap();
        assert!(matches!(memory_answer(&live, &rx, Colour(9, 2, 3)), Err(Error::Refused(_))));
        memory_fault(after);
        let next = || loop {
            if let Event::State { id: LightId::Ram, state } = rx.recv_timeout(Duration::from_secs(7)).unwrap() { return state; }
        };
        let first = next();
        assert!(matches!(first, Err(Error::Refused(_))), "{after}, held: {first:?}");
        drop(held);
        desk_control::engine::Engine::new(None).send_waiting();
        for _ in 0..2 {
            let state = next();
            assert!(matches!(state, Err(Error::Refused(_))), "{after}, saved: {state:?}");
        }
        live.finish();
    }
    memory_fault("");
}
