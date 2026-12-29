//! The real pipe, with this test on both ends and made-up sticks behind it.

use std::sync::Arc;

use desk_ram::Show;

use super::*;
use crate::fake::Fake;
use crate::wire::Speed;

fn me() -> String {
    std::env::current_exe().unwrap().to_string_lossy().into_owned()
}

/// Whoever is running the test, as the pipe's rule wants them.
fn my_user() -> String {
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::*;
    unsafe {
        let mut token = null_mut();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token);
        let (mut room, mut size) = ([0u64; 32], 0);
        assert!(GetTokenInformation(token, TokenUser, room.as_mut_ptr().cast(), 256, &mut size) != 0);
        CloseHandle(token);
        let mut text = null_mut();
        ConvertSidToStringSidW((*room.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut text);
        let end = (0..).find(|&i| *text.add(i) == 0).unwrap();
        let out = String::from_utf16_lossy(std::slice::from_raw_parts(text, end));
        LocalFree(text.cast());
        out
    }
}

struct Running {
    name: String,
    stop: Arc<Event>,
    thread: Option<std::thread::JoinHandle<u32>>,
}

/// `thread` gives back how many times the driver was opened.
fn start(name: &str, program: String, idle: Duration) -> Running {
    let name = format!(r"\\.\pipe\desk-ram-test-{name}-{}", std::process::id());
    let stop = Arc::new(Event::new());
    let (ready, wait) = std::sync::mpsc::channel();
    let (n, s) = (name.clone(), stop.clone());
    let thread = std::thread::spawn(move || {
        let mut fake = Fake::at([0x77, 0x77]);
        let door = Door::new(&n, &my_user()).unwrap();
        ready.send(()).unwrap();
        door.serve(&Allowed { user: my_user(), programs: vec![r"C:\nothing\here.exe".into(), program] }, &mut fake, idle, &s);
        fake.0.borrow().opened
    });
    wait.recv().unwrap();
    Running { name, stop, thread: Some(thread) }
}

impl Running {
    /// The way the app asks. The pipe takes a moment between callers.
    fn ask(&self, ask: Ask) -> Answer {
        self.send(&ask.pack()).and_then(|m| Answer::read(&m)).unwrap()
    }

    fn send(&self, message: &[u8]) -> Option<Vec<u8>> {
        unsafe {
            let h = loop {
                let h = CreateFileW(wide(&self.name).as_ptr(), GENERIC_READ | GENERIC_WRITE, 0, null(), OPEN_EXISTING, 0, null_mut());
                if h != INVALID_HANDLE_VALUE {
                    break h;
                }
                assert_eq!(GetLastError(), ERROR_PIPE_BUSY);
                std::thread::sleep(Duration::from_millis(1));
            };
            let mode = PIPE_READMODE_MESSAGE;
            SetNamedPipeHandleState(h, &mode, null(), null());
            let (mut answer, mut got) = ([0u8; ANSWER_SIZE], 0);
            let ok = WriteFile(h, message.as_ptr(), message.len() as u32, &mut got, null_mut()) != 0
                && ReadFile(h, answer.as_mut_ptr(), ANSWER_SIZE as u32, &mut got, null_mut()) != 0;
            CloseHandle(h);
            ok.then(|| answer[..got as usize].to_vec())
        }
    }

    fn end(mut self) -> u32 {
        self.stop.set();
        self.thread.take().unwrap().join().unwrap()
    }
}

#[test]
fn a_colour_goes_all_the_way_through() {
    a_colour_goes_through("through");
}

/// outside.rs does this again once the helper is shut.
pub fn a_colour_goes_through(name: &str) {
    let r = start(name, me().to_uppercase(), IDLE);
    let show = Show::solid([1, 2, 3]);
    assert_eq!(r.ask(Ask::Show(show)), Answer::Done);
    let Answer::Found(seen) = r.ask(Ask::Find) else { panic!() };
    assert!(seen.iter().all(|s| s.direct && s.colours == [[1, 2, 3]; 8]));
    assert_eq!(r.ask(Ask::Show(Show::Wave { back: false, speed: Speed::Fast })), Answer::Done);
    // And with the app's own way of asking, once the pipe is free again.
    let until = std::time::Instant::now() + Duration::from_secs(10);
    let answer = loop {
        if let Some(a) = desk_ram::ask_at(&r.name, &Ask::Show(Show::Off)) {
            break a;
        }
        assert!(std::time::Instant::now() < until, "the pipe never came free");
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(answer, Ok(Answer::Done));
    assert_eq!(r.end(), 4);
}

#[test]
fn losing_the_pipe_after_the_request_is_a_failure_not_a_slow_start() {
    let name = format!(r"\\.\pipe\desk-ram-test-lost-{}", std::process::id());
    let ask = Ask::Show(Show::Off);
    assert!(desk_ram::ask_at(&name, &ask).is_none());
    let door = Door::new(&name, &my_user()).unwrap();
    let client = std::thread::spawn(move || desk_ram::ask_at(&name, &ask));
    let stop = Event::new();
    assert!(matches!(door.wait(|o| unsafe { ConnectNamedPipe(door.pipe, o) }, PATIENCE, &stop), Waited::Got(_)));
    let mut message = [0; ASK_SIZE];
    let read = door.wait(|o| unsafe { ReadFile(door.pipe, message.as_mut_ptr(), ASK_SIZE as u32, null_mut(), o) }, PATIENCE, &stop);
    assert!(matches!(read, Waited::Got(ASK_SIZE)));
    assert_eq!(Ask::read(&message), Some(ask));
    drop(door); // The command got through, but the reply never did.
    assert!(matches!(client.join().unwrap(), Some(Err(_))));
}

/// Rocker's own way of asking, once the pipe is free.
fn ask_as_rocker(r: &Running, ask: Ask) -> Answer {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(answer) = desk_ram::ask_at(&r.name, &ask) {
            return answer.unwrap();
        }
        assert!(Instant::now() < until, "the pipe never came free");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_colour_is_only_known_once_the_caller_has_its_answer() {
    let show = Ask::Show(Show::solid([1, 2, 3]));
    // Rocker says it has the answer, so the same colour again doesn't open the driver.
    let r = start("heard", me(), IDLE);
    assert_eq!([ask_as_rocker(&r, show), ask_as_rocker(&r, show)], [Answer::Done, Answer::Done]);
    assert_eq!(r.end(), 1);
    // This caller goes without a word. For all the helper knows it was cut off, so the colour goes out again.
    let r = start("unheard", me(), IDLE);
    assert_eq!([r.ask(show), r.ask(show)], [Answer::Done, Answer::Done]);
    assert_eq!(r.end(), 2);
    // The same when only the answer to a look is lost.
    let r = start("unheard-look", me(), IDLE);
    assert_eq!(ask_as_rocker(&r, show), Answer::Done);
    assert!(matches!(r.ask(Ask::Look), Answer::Found(_)));
    assert_eq!(ask_as_rocker(&r, show), Answer::Done);
    assert_eq!(r.end(), 3);
}

#[test]
fn another_program_is_refused() {
    let r = start("other", r"C:\Program Files\Other\other.exe".into(), IDLE);
    for ask in [Ask::Find, Ask::Look, Ask::Forget, Ask::Show(Show::Off)] {
        assert_eq!(r.ask(ask), Answer::No("only Desk Control may ask".into()));
    }
    assert_eq!(r.end(), 0, "the driver was never opened");
}

#[test]
fn another_windows_user_cannot_even_open_it() {
    // The rule names only Windows itself and the one user. S-1-5-32-546 is Guests.
    let name = format!(r"\\.\pipe\desk-ram-test-user-{}", std::process::id());
    let _door = Door::new(&name, "S-1-5-32-546").unwrap();
    let h = unsafe { CreateFileW(wide(&name).as_ptr(), GENERIC_READ | GENERIC_WRITE, 0, null(), OPEN_EXISTING, 0, null_mut()) };
    assert_eq!((h, unsafe { GetLastError() }), (INVALID_HANDLE_VALUE, ERROR_ACCESS_DENIED));
    assert!(Door::new(&name, "S-1-5-32-546").is_err(), "nobody can put a second one beside it");
    assert!(Door::new(&format!("{name}-2"), "nobody)(A;;GA;;;WD").is_err(), "the user's name can't carry a rule of its own");
}

#[test]
fn nonsense_is_refused_and_the_next_caller_is_still_served() {
    let r = start("nonsense", me(), IDLE);
    let no = Answer::No("that isn't something this can be asked".into());
    let mut addressed = Ask::Show(Show::Off).pack();
    addressed[4] = 0x50; // an address smuggled into an unused byte
    for bad in [&[0u8; 64][..], &[1], &[7; 65], &addressed] {
        assert_eq!(Answer::read(&r.send(bad).unwrap()), Some(no.clone()));
    }
    assert_eq!(r.send(&[0; 4000]), None, "too long to be read at all");
    assert_eq!(r.ask(Ask::Find), r.ask(Ask::Find));
    assert_eq!(r.end(), 2);
}

#[test]
fn it_ends_by_itself_and_a_silent_caller_does_not_hold_it() {
    let r = start("idle", me(), Duration::from_millis(200));
    let h = unsafe { CreateFileW(wide(&r.name).as_ptr(), GENERIC_READ | GENERIC_WRITE, 0, null(), OPEN_EXISTING, 0, null_mut()) };
    assert_ne!(h, INVALID_HANDLE_VALUE);
    let from = Instant::now();
    let Running { thread, .. } = r;
    assert_eq!(thread.unwrap().join().unwrap(), 0);
    assert!(from.elapsed() < Duration::from_secs(3), "{:?}", from.elapsed());
    unsafe { CloseHandle(h) };
}

#[test]
fn delivery_a_failed_local_look_invalidates_the_helpers_colour() {
    struct Local(String);
    impl desk_ram::Link for Local {
        fn there(&self) -> bool { true }
        fn ask(&self, ask: &Ask) -> std::result::Result<Answer, desk_ram::Trouble> {
            if *ask == Ask::Look {
                return Err(desk_ram::Trouble::Failed("failed before reaching the pipe".into()));
            }
            let end = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(done) = desk_ram::ask_at(&self.0, ask) {
                    return done.map_err(desk_ram::Trouble::Failed);
                }
                assert!(Instant::now() < end);
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
    let r = start("failed-local-look", me(), IDLE);
    let mut ram = desk_ram::Ram::with(Box::new(Local(r.name.clone()))).unwrap();
    let colour = Show::solid([1, 2, 3]);
    ram.show(colour).unwrap();
    assert!(ram.look().is_err());
    ram.show(colour).unwrap();
    assert_eq!(r.end(), 2, "the second explicit pick must reach the stand-in wires");
}
