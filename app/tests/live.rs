//! The lights' threads, against the stand-in devices. Never a real one.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, channel};
use std::thread::sleep;
use std::time::Duration;

use desk_control::aura::Order;
use desk_control::live::{Event, Live};
use desk_control::look::{Colour, Direction, Effect, Light, LightId, Look, Speed};
use desk_control::settings::Setup;
use desk_control::tune::Tune;

/// Both tests share the one set of stand-ins, so they run one after the other.
static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn folder() -> &'static PathBuf {
    static FOLDER: OnceLock<PathBuf> = OnceLock::new();
    FOLDER.get_or_init(|| {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("desk-control-live");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        desk_control::fake::start(&dir);
        dir
    })
}

fn begin(setup: Setup) -> (Live, Receiver<Event>) {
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

/// Two hundred colours in about a second, to all three.
fn drag(live: &Live) {
    for i in 1..=200u8 {
        for id in LightId::ALL {
            assert!(live.set(id, &Light::solid(Colour(i, 0, 9))));
        }
        sleep(Duration::from_millis(4));
    }
}

#[test]
fn dragging_sends_only_the_newest_colour_and_checks_once() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let (live, rx) = begin(Setup::default());
    drag(&live);
    let mut done = settled(&rx, 4);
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
