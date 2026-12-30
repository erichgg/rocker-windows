use std::sync::Mutex;

use super::*;

const TOP: u32 = 2; // the other half of Windows' setting, which has to come back too

/// A bar in memory. `slow` answers are the old one, as Windows does just after a change.
#[derive(Default)]
struct Fake { state: Mutex<u32>, sets: Mutex<Vec<u32>>, stuck: Cell<bool>, gone: Cell<bool>, slow: Cell<u32>, old: Cell<u32> }

impl Bar for Fake {
    fn state(&self) -> Option<u32> {
        if self.gone.get() { return None; }
        if self.slow.get() > 0 { self.slow.set(self.slow.get() - 1); return Some(self.old.get()); }
        Some(*self.state.lock().unwrap())
    }
    fn set(&self, state: u32) {
        self.sets.lock().unwrap().push(state);
        if !self.stuck.get() { *self.state.lock().unwrap() = state; }
    }
}

impl Fake {
    fn at(state: u32) -> Fake { Fake { state: Mutex::new(state), ..Fake::default() } }
    fn now(&self) -> u32 { *self.state.lock().unwrap() }
    fn sets(&self) -> usize { self.sets.lock().unwrap().len() }
}

fn home(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("rocker-edge-bar-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    folder
}

/// A Rocker that was ended while the bar slid away: a program number nobody has.
fn ended(home: &Path, state: u32) { fs::write(home.join(MARKER), format!("{state} 4294967292 7\n")).unwrap(); }

#[test]
fn it_slides_away_and_his_own_setting_comes_back() {
    for own in [0, TOP] {
        let (bar, home) = (Fake::at(own), home(&format!("back{own}")));
        assert_eq!(take(&bar, &home), Went::Done);
        assert_eq!(bar.now(), own | ABS_AUTOHIDE);
        assert_eq!(put_back(&bar, &home, false), Went::Done);
        assert_eq!((bar.now(), bar.sets()), (own, 2));
        assert!(fs::read_dir(&home).unwrap().next().is_none(), "something was left behind");
    }
}

#[test]
fn a_bar_he_hides_himself_is_left_alone() {
    let (bar, home) = (Fake::at(ABS_AUTOHIDE | TOP), home("his"));
    assert_eq!(take(&bar, &home), Went::Done);
    assert_eq!(put_back(&bar, &home, false), Went::Done);
    assert_eq!((bar.now(), bar.sets()), (ABS_AUTOHIDE | TOP, 0));
}

#[test]
fn turning_it_off_himself_in_between_stands() {
    let (bar, home) = (Fake::at(0), home("changed"));
    take(&bar, &home);
    *bar.state.lock().unwrap() = 0;
    assert_eq!(put_back(&bar, &home, false), Went::Done);
    assert_eq!((bar.now(), bar.sets()), (0, 1));
    assert!(!home.join(MARKER).exists());
}

#[test]
fn a_rocker_that_was_ended_doesnt_leave_it_hidden() {
    // The tray, and the next Rocker on the second screen, both know what it was.
    let (bar, folder) = (Fake::at(ABS_AUTOHIDE), home("ended"));
    ended(&folder, 0);
    assert_eq!(put_back(&bar, &folder, false), Went::Done);
    assert_eq!(bar.now(), 0);

    let (bar, folder) = (Fake::at(ABS_AUTOHIDE), home("ended2"));
    ended(&folder, 0);
    assert_eq!(take(&bar, &folder), Went::Done);
    assert_eq!(bar.sets(), 0);
    assert_eq!(put_back(&bar, &folder, false), Went::Done);
    assert_eq!(bar.now(), 0, "it took the last Rocker's setting for his own");
}

#[test]
fn a_note_that_cant_be_read_still_brings_the_bar_back() {
    for text in ["", "rubbish", "3"] {
        let (bar, home) = (Fake::at(ABS_AUTOHIDE | TOP), home("unread"));
        fs::write(home.join(MARKER), text).unwrap();
        assert_eq!(put_back(&bar, &home, false), Went::Done);
        assert_eq!(bar.now() & ABS_AUTOHIDE, 0, "{text:?}");
    }
}

#[test]
fn the_tray_leaves_it_while_the_other_rocker_still_shows() {
    let (bar, home) = (Fake::at(ABS_AUTOHIDE), home("alive"));
    // Another program that runs now, and began when it says.
    let mut other = std::process::Command::new("cmd").args(["/c", "pause"]).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).spawn().unwrap();
    fs::write(home.join(MARKER), format!("0 {} {}\n", other.id(), began(other.id()).unwrap())).unwrap();
    assert_eq!(put_back(&bar, &home, false), Went::Done);
    assert_eq!((bar.now(), bar.sets()), (ABS_AUTOHIDE, 0));
    // With one screen there's nothing left for it to fill.
    assert_eq!(put_back(&bar, &home, true), Went::Done);
    assert_eq!(bar.now(), 0);
    // The same number, and another program.
    fs::write(home.join(MARKER), format!("0 {} 7\n", other.id())).unwrap();
    bar.set(ABS_AUTOHIDE);
    assert_eq!(put_back(&bar, &home, false), Went::Done);
    assert_eq!(bar.now(), 0);
    drop(other.stdin.take());
    let _ = other.kill();
    let _ = other.wait();
}

#[test]
fn the_dock_and_this_never_take_each_others_setting_for_his() {
    // The dock is still giving the bar back.
    let (bar, folder) = (Fake::at(ABS_AUTOHIDE), home("dock"));
    fs::write(folder.join(wire::MARKER), "0").unwrap();
    assert_eq!(take(&bar, &folder), Went::Again);
    assert!(!folder.join(MARKER).exists());
    // It has let go, and Windows still says what the dock had set. The dock wrote down what it was.
    fs::remove_file(folder.join(wire::MARKER)).unwrap();
    fs::write(folder.join(OWED), format!("{TOP}\nmore\n")).unwrap();
    assert_eq!(take(&bar, &folder), Went::Done);
    assert_eq!(put_back(&bar, &folder, false), Went::Done);
    assert_eq!(bar.now(), TOP);

    // The dock comes back before this has put the setting back. It becomes the dock's note.
    let (bar, folder) = (Fake::at(TOP), home("dock2"));
    take(&bar, &folder);
    hand_over(&folder);
    assert_eq!(fs::read_to_string(folder.join(OWED)).unwrap().trim(), TOP.to_string());
    assert!(!folder.join(MARKER).exists());
    let sets = bar.sets();
    assert_eq!(put_back(&bar, &folder, false), Went::Done);
    assert_eq!(bar.sets(), sets, "both put it back");
    // A note the dock already had is the older one, so it stands.
    fs::write(folder.join(OWED), "0\n").unwrap();
    ended(&folder, TOP);
    hand_over(&folder);
    assert_eq!(fs::read_to_string(folder.join(OWED)).unwrap(), "0\n");
    assert!(!folder.join(MARKER).exists());
    // Nothing to hand over makes no note.
    fs::remove_file(folder.join(OWED)).unwrap();
    hand_over(&folder);
    assert!(!folder.join(OWED).exists());
}

#[test]
fn a_bar_that_wont_change_keeps_the_note() {
    let (bar, home) = (Fake::at(0), home("stuck"));
    take(&bar, &home);
    bar.stuck.set(true);
    assert_eq!(put_back(&bar, &home, false), Went::Again);
    assert!(home.join(MARKER).exists(), "it forgot that something is still to be put back");
    bar.stuck.set(false);
    bar.gone.set(true);
    assert_eq!(put_back(&bar, &home, false), Went::Again);
    bar.gone.set(false);
    assert_eq!(put_back(&bar, &home, false), Went::Done);
    assert_eq!(bar.now(), 0);
}

#[test]
fn an_answer_that_lags_is_waited_for() {
    let (bar, home) = (Fake::at(0), home("slow"));
    bar.old.set(0);
    assert_eq!(take(&bar, &home), Went::Done);
    (bar.old.set(ABS_AUTOHIDE), bar.slow.set(5));
    assert_eq!(put_back(&bar, &home, false), Went::Done);
    assert_eq!(bar.now(), 0);
}

#[test]
fn a_full_disk_leaves_the_bar_as_it_is() {
    let (bar, home) = (Fake::at(0), home("disk"));
    fs::remove_dir_all(&home).unwrap();
    assert_eq!(take(&bar, &home), Went::Again);
    assert_eq!((bar.now(), bar.sets()), (0, 0));
}

#[test]
fn only_a_window_that_fills_another_screen_counts() {
    let edge = [2560, 0, 5120, 672]; // the bar still has 48 of its 720
    assert!(fills([2560, 0, 5120, 720], edge, false));
    assert!(fills([2560, 0, 5120, 672], edge, false));
    assert!(!fills([2560, 0, 5120, 720], edge, true), "the main screen keeps its bar");
    assert!(!fills([2600, 0, 5120, 720], edge, false));
    assert!(!fills([2560, 0, 5120, 600], edge, false));
}

struct Shared(std::sync::Arc<Fake2>);
#[derive(Default)]
struct Fake2(Mutex<(u32, Vec<u32>)>);
impl Bar for Shared {
    fn state(&self) -> Option<u32> { Some(self.0.0.lock().unwrap().0) }
    fn set(&self, state: u32) { let mut s = self.0.0.lock().unwrap(); s.0 = state; s.1.push(state); }
}

#[test]
fn moving_back_and_forth_ends_as_it_began() {
    let (bar, home) = (std::sync::Arc::new(Fake2::default()), home("worker"));
    let (tx, rx) = channel();
    let (b, h) = (bar.clone(), home.clone());
    let t = std::thread::spawn(move || work(&Shared(b), &h, &rx, Duration::from_millis(60), Duration::from_millis(60), &|_| ()));
    // His disk can be slow, and what it was is on the disk before anything changes. So wait for it, and not for a time.
    let becomes = |state: u32| {
        let end = Instant::now() + Duration::from_secs(5);
        while bar.0.lock().unwrap().0 != state && Instant::now() < end { std::thread::sleep(Duration::from_millis(5)); }
        std::thread::sleep(Duration::from_millis(150));
        bar.0.lock().unwrap().clone()
    };
    // A window dragged across: no more than one change comes of it.
    for n in 0..9 { tx.send(Ask::Want(n % 2 == 0)).unwrap(); }
    assert_eq!(becomes(ABS_AUTOHIDE), (ABS_AUTOHIDE, vec![ABS_AUTOHIDE]));
    // Gone for a moment and back, as when the window is minimised and brought up again: nothing changes.
    for want in [false, true] {
        tx.send(Ask::Want(want)).unwrap();
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(becomes(ABS_AUTOHIDE), (ABS_AUTOHIDE, vec![ABS_AUTOHIDE]));
    tx.send(Ask::Want(false)).unwrap();
    assert_eq!(becomes(0).0, 0);
    tx.send(Ask::Want(true)).unwrap();
    assert_eq!(becomes(ABS_AUTOHIDE).0, ABS_AUTOHIDE);
    let (done, wait) = channel();
    tx.send(Ask::Leave(done)).unwrap();
    wait.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(bar.0.lock().unwrap().0, 0);
    t.join().unwrap();
    // Nothing is left running, and closing before anything was asked changes nothing.
    assert!(!home.join(MARKER).exists());
}

#[test]
fn it_shares_the_bar_with_the_dock() {
    let (bar, home) = (std::sync::Arc::new(Fake2::default()), home("both"));
    let (tx, rx) = channel();
    let (b, h) = (bar.clone(), home.clone());
    let t = std::thread::spawn(move || work(&Shared(b), &h, &rx, Duration::from_millis(30), Duration::from_millis(30), &|_| ()));
    let state = || bar.0.lock().unwrap().0;
    let sets = || bar.0.lock().unwrap().1.len();
    let pause = || std::thread::sleep(Duration::from_millis(400));
    let dock = |on: bool| {
        if on {
            hand_over(&home);
            fs::write(home.join(wire::MARKER), "0").unwrap();
            bar.0.lock().unwrap().0 = ABS_AUTOHIDE;
        } else {
            bar.0.lock().unwrap().0 = 0;
            let _ = fs::remove_file(home.join(OWED));
            fs::remove_file(home.join(wire::MARKER)).unwrap();
        }
    };
    // The dock has it first. There's nothing to change, and no note of the dock's setting as his.
    dock(true);
    tx.send(Ask::Want(true)).unwrap();
    pause();
    assert_eq!((sets(), home.join(MARKER).exists()), (0, false));
    // It gives the bar back, and the wide screen still needs it away.
    dock(false);
    pause();
    assert_eq!((state(), home.join(MARKER).exists()), (ABS_AUTOHIDE, true));
    // It comes again, and takes the note over.
    dock(true);
    pause();
    assert_eq!((state(), home.join(MARKER).exists()), (ABS_AUTOHIDE, false));
    dock(false);
    pause();
    assert_eq!((state(), home.join(MARKER).exists()), (ABS_AUTOHIDE, true));
    // It came and went between two looks.
    dock(true);
    dock(false);
    pause();
    assert_eq!((state(), home.join(MARKER).exists()), (ABS_AUTOHIDE, true));
    // He turns it off himself, and that stands.
    bar.0.lock().unwrap().0 = 0;
    pause();
    assert_eq!(state(), 0);
    // The wide layout leaves while the dock has the bar: the dock keeps it.
    tx.send(Ask::Want(true)).unwrap();
    pause();
    dock(true);
    tx.send(Ask::Want(false)).unwrap();
    pause();
    assert_eq!((state(), home.join(MARKER).exists()), (ABS_AUTOHIDE, false));
    dock(false);
    pause();
    assert_eq!(state(), 0, "nobody wants it away any more");
    drop(tx);
    t.join().unwrap();
}
