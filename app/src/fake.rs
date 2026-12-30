//! Stand-in devices, so a test never touches the real ones or his settings.
//!
//! With DESK_CONTROL_FAKE set to a folder, the whole program uses these devices and keeps its settings
//! and log in that folder. Listing names in gone.txt there (keyboard, mousemat, board, mouse) unplugs
//! them. Everything sent is written to sent.log with a time. Speeds are from desk.log, 26 Dec 2026.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
#[cfg(not(feature = "released"))]
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::error::{Error, Result, hex, unhex};
use crate::hid::{FeaturePort, HidInfo, ReportPort};
#[cfg(not(feature = "released"))]
use crate::memory::Memory;

struct Fake {
    folder: PathBuf,
    start: Instant,
    state: Mutex<State>,
    ram: desk_ram::Made,
}

#[derive(Default)]
struct State {
    /// Per Razer device: what it shows, and its brightness.
    effect: BTreeMap<&'static str, Vec<u8>>,
    brightness: BTreeMap<&'static str, u8>,
    dpi: u16,
    rate_ms: u8,
    mode: u8,
    sectors: BTreeMap<u16, Vec<u8>>,
    /// Sector being written, and what's arrived so far.
    writing: Option<(u16, Vec<u8>)>,
}

#[cfg(not(feature = "released"))]
static FAKE: OnceLock<Option<Fake>> = OnceLock::new();

#[cfg(not(feature = "released"))]
fn make(folder: PathBuf) -> Fake {
    let mut state = State { dpi: 1250, rate_ms: 1, mode: 2, ..State::default() };
    for (name, zone) in [("keyboard", 5), ("mousemat", 4)] {
        state.effect.insert(name, vec![0, zone, 1, 0, 0, 1, 0, 0xDC, 0xFF, 0, 0, 0]);
        state.brightness.insert(name, 255);
    }
    match fs::read_to_string(folder.join("memory.json")) {
        Ok(text) => {
            if let Ok(memory) = serde_json::from_str::<Memory>(&text) {
                state.sectors.insert(0, unhex(&memory.directory).unwrap_or_default());
                memory.profiles.iter().for_each(|p| drop(state.sectors.insert(p.sector, p.bytes().unwrap_or_default())));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => state.sectors = mouse_sectors(),
        Err(_) => {}
    }
    Fake { folder, start: Instant::now(), state: Mutex::new(state), ram: Default::default() }
}

#[cfg(not(feature = "released"))]
fn mouse_sectors() -> BTreeMap<u16, Vec<u8>> {
    use crate::onboard::{Action, checksum};
    let mut directory = vec![255; 255];
    directory[..4].copy_from_slice(&[0, 1, 1, 0]);
    let mut profile = vec![255; 255];
    profile[..3].copy_from_slice(&[1, 2, 0]);
    for (i, dpi) in [800u16, 1000, 1250, 2400, 3200].into_iter().enumerate() {
        profile[3 + 2 * i..5 + 2 * i].copy_from_slice(&dpi.to_le_bytes());
    }
    let actions = ["left", "right", "middle", "back", "dpi-shift", "forward", "tilt-left", "tilt-right", "profile-cycle", "dpi-up", "dpi-down"];
    for (i, name) in actions.into_iter().enumerate() {
        profile[32 + 4 * i..36 + 4 * i].copy_from_slice(&Action::parse(name).expect("fixture action").0);
    }
    for sector in [&mut directory, &mut profile] {
        let checksum = checksum(&sector[..253]);
        sector[253..].copy_from_slice(&checksum.to_be_bytes());
    }
    BTreeMap::from([(0, directory), (1, profile)])
}

/// Use the stand-ins from here on. For tests, which must call this before anything opens a device.
#[cfg(not(feature = "released"))]
pub fn start(folder: &Path) {
    let set = FAKE.set(Some(make(folder.to_path_buf()))).is_ok();
    assert!(set || on(), "a real device could already have been opened");
}

#[cfg(not(feature = "released"))]
fn fake() -> Option<&'static Fake> {
    FAKE.get_or_init(|| asked().or_else(unit_tests).map(make)).as_ref()
}

/// This crate's own unit tests share one process, and whichever asks first decides for all of them. So they always get the
/// stand-ins, and none of them can reach a real device by running in another order.
#[cfg(not(feature = "released"))]
fn unit_tests() -> Option<PathBuf> {
    cfg!(test).then(|| std::env::temp_dir().join(format!("desk-control-test-{}", std::process::id())))
}

/// The folder a test names with DESK_CONTROL_FAKE.
#[cfg(not(feature = "released"))]
pub(crate) fn asked() -> Option<PathBuf> {
    std::env::var_os("DESK_CONTROL_FAKE").map(PathBuf::from)
}

/// The installed build has no switch or store for stand-ins. Returning here lets the
/// compiler discard callers' test branches without reading a OnceLock at runtime.
#[cfg(feature = "released")]
fn fake() -> Option<&'static Fake> {
    None
}

pub fn on() -> bool {
    fake().is_some()
}

/// Write down something that would have happened.
pub fn note(folder: &Path, what: &str) {
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(folder.join("sent.log")) {
        let _ = f.write_all(format!("{what}\n").as_bytes());
    }
}

pub fn folder() -> Option<PathBuf> {
    fake().map(|f| f.folder.clone())
}

/// The apps and the megabytes a test pretends they have, one to a line. See tests/stage_history.py.
pub fn staged() -> Vec<(String, u64)> {
    let text = folder().and_then(|f| fs::read_to_string(f.join("staged.txt")).ok()).unwrap_or_default();
    text.lines().filter_map(|l| l.trim().rsplit_once(' ')).filter_map(|(app, mb)| Some((app.into(), mb.parse().ok()?))).collect()
}

const DEVICES: [(&str, u16, u16, u16, u16, usize); 4] = [
    ("keyboard", 0x1532, 0x0293, 0x0001, 0x0002, 91),
    ("mousemat", 0x1532, 0x0C02, 0x0001, 0x0002, 91),
    ("board", 0x0B05, 0x19AF, 0xFF72, 0x00A1, 0),
    ("mouse", 0x046D, 0xC099, 0xFF00, 0x0002, 0),
];

fn gone(name: &str) -> bool {
    let text = fake().and_then(|f| fs::read_to_string(f.folder.join("gone.txt")).ok()).unwrap_or_default();
    text.split_whitespace().any(|g| g == name)
}

pub fn enumerate() -> Option<Vec<HidInfo>> {
    on().then(|| {
        #[cfg(not(feature = "released"))]
        if fake().is_some_and(|f| f.folder.join("other-inputs").is_file()) {
            return vec![
                HidInfo::fake("keys", 0xbeef, 0x7100, 1, 6, 91),
                HidInfo::fake("pointer", 0xbeef, 0x7101, 1, 2, 0),
                HidInfo::fake("touch", 0xbeef, 0x7102, 0x0d, 4, 0),
                HidInfo::fake("lights", 0xbeef, 0x7103, 0x59, 1, 0),
            ];
        }
        let here = DEVICES.iter().filter(|d| !gone(d.0));
        here.map(|&(name, vid, pid, page, usage, feature)| HidInfo::fake(name, vid, pid, page, usage, feature)).collect()
    })
}

/// The made-up game that's running, if there is one.
pub fn game() -> Option<String> {
    fs::read_to_string(fake()?.folder.join("game.txt")).ok()
}

/// The made-up sticks, unless gone.txt names them. A program's name in game.txt is a game that's running.
pub struct Sticks;

/// Stop a stand-in at an exact point until the test releases it.
pub fn ram_pause(point: &str) {
    let Some(dir) = folder() else { return };
    let hold = dir.join(format!("hold-{point}"));
    if !hold.exists() { return }
    fs::write(dir.join(format!("at-{point}")), "").unwrap();
    let end = Instant::now() + Duration::from_secs(8);
    while hold.exists() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
}

impl desk_ram::Link for Sticks {
    fn ask(&self, ask: &desk_ram::wire::Ask) -> std::result::Result<desk_ram::wire::Answer, desk_ram::Trouble> {
        use desk_ram::Trouble;
        use desk_ram::wire::{Answer, Ask};
        let fake = fake().expect("only made when the stand-ins are on");
        if *ask == Ask::Forget { return Ok(Answer::Done); }
        if gone("ram") { return Err(Trouble::Failed("the made-up memory light disappeared".into())); }
        let fault = fs::read_to_string(fake.folder.join("ram-fault.txt")).unwrap_or_default();
        if fault == "starting" { return Err(Trouble::Busy("the helper is starting".into())); }
        if fault == "busy" {
            note(&fake.folder, "ram-busy");
            return Ok(Answer::Busy("the controller is busy".into()));
        }
        match ask {
            Ask::Look => { note(&fake.folder, "ram-look"); ram_pause("look"); }
            Ask::Find => note(&fake.folder, "ram-check"),
            Ask::Forget | Ask::Show(_) => {}
        }
        // The first helper doesn't know this question.
        if *ask == Ask::Look && fault == "unaddressed" {
            return Ok(Answer::No("the memory lights can't be read until they've been given a colour".into()));
        }
        if *ask == Ask::Look && fake.folder.join("ram-first-helper.txt").exists() {
            return Ok(Answer::No("that isn't something this can be asked".into()));
        }
        if let Ask::Show(show) = ask {
            ram_pause("send");
            note(&fake.folder, &format!("{} ram {show:?}", fake.start.elapsed().as_millis()));
            if fault == "send" { return Ok(Answer::No("the wires failed on send".into())); }
        } else if fault == "read" {
            return Ok(Answer::No("the wires failed on readback".into()));
        }
        fake.ram.game(game().as_deref());
        let state = fake.folder.join("ram-show.bin");
        // Opening another editor or tray panel should see the same made-up light. Session holds the device lock here.
        if !matches!(ask, Ask::Show(_))
            && let Some(previous @ Ask::Show(_)) = fs::read(&state).ok().and_then(|bytes| Ask::read(&bytes))
        {
            fake.ram.ask(&previous)?;
        }
        let mut answer = fake.ram.ask(ask)?;
        if let Answer::Found(seen) = &mut answer && fault == "mismatch" {
            seen[1].colours[7][2] ^= 1;
        }
        if matches!(ask, Ask::Show(_)) && answer == Answer::Done {
            fs::write(state, ask.pack()).map_err(|e| Trouble::Failed(e.to_string()))?;
            if fault == "lost-gone" { fs::write(fake.folder.join("gone.txt"), "ram").unwrap(); }
            if matches!(fault.as_str(), "lost" | "lost-gone") { return Err(Trouble::Failed("the helper lost its reply".into())); }
        }
        Ok(answer)
    }

    fn there(&self) -> bool {
        if std::thread::current().name() == Some("test-tray") { ram_pause("offered"); }
        !gone("ram")
    }
}

pub fn port(name: &'static str) -> Port {
    Port { name, answer: Mutex::default() }
}

pub fn name_of(pid: u16) -> &'static str {
    DEVICES.iter().find(|d| d.2 == pid).map_or("unknown", |d| d.0)
}

pub struct Port {
    name: &'static str,
    answer: Mutex<Option<Vec<u8>>>,
}

impl Port {
    fn begin(&self, data: &[u8]) -> Result<&'static Fake> {
        let fake = fake().expect("only made when the stand-ins are on");
        // A test can make a device take this many milliseconds for each question, as "mouse 400".
        if let Ok(slow) = fs::read_to_string(fake.folder.join("slow.txt"))
            && let Some(ms) = slow.lines().find_map(|l| l.strip_prefix(self.name)?.trim().parse().ok())
        {
            std::thread::sleep(Duration::from_millis(ms));
        }
        if gone(self.name) {
            return Err(Error::Windows { what: "talking to the device", code: 1167 }); // not connected
        }
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(fake.folder.join("sent.log")) {
            // In one piece, because three threads write here.
            let line = format!("{} {} {}\n", fake.start.elapsed().as_millis(), self.name, hex(data).trim_end_matches("00"));
            let _ = f.write_all(line.as_bytes());
        }
        Ok(fake)
    }

    fn put(&self, answer: Vec<u8>) {
        *self.answer.lock().unwrap() = Some(answer);
    }
}

/// The Razer pair.
impl FeaturePort for Port {
    fn set(&self, data: &[u8]) -> Result<()> {
        let fake = self.begin(data)?;
        let mut s = fake.state.lock().unwrap();
        // In a file, because the tray and the window are two programs looking at one keyboard.
        let file = fake.folder.join(format!("{}.lit", self.name));
        if let Some(mut lit) = fs::read_to_string(&file).ok().and_then(|t| unhex(&t)).filter(|b| b.len() == 13) {
            s.brightness.insert(self.name, lit.pop().expect("thirteen of them"));
            s.effect.insert(self.name, lit);
        }
        let mut reply = data.to_vec();
        reply[1] = 2; // done
        let args = &data[9..89];
        match (data[7], data[8]) {
            (0x00, 0x81) => reply[9..11].copy_from_slice(&[1, 3]),
            (0x0F, 0x82) => reply[9..21].copy_from_slice(&s.effect[self.name]),
            (0x0F, 0x84) => reply[11] = s.brightness[self.name],
            (0x0F, 0x04) => drop(s.brightness.insert(self.name, args[2])),
            (0x0F, 0x02) if self.name == "mousemat" && matches!(args[2], 4 | 7 | 10) => reply[1] = 3, // it has one light
            (0x0F, 0x03) if self.name == "keyboard" => {
                let _ = fs::write(fake.folder.join(format!("row-{}.lit", args[2])), hex(&args[5..5 + 66]));
            }
            (0x0F, 0x02) => drop(s.effect.insert(self.name, args[..12].to_vec())),
            _ => reply[1] = 5,
        }
        if matches!((data[7], data[8]), (0x0F, 0x02 | 0x04)) {
            let mut lit = s.effect[self.name].clone();
            lit.push(s.brightness[self.name]);
            let _ = fs::write(&file, hex(&lit));
        }
        self.put(reply);
        Ok(())
    }

    fn get(&self) -> Result<Vec<u8>> {
        self.answer.lock().unwrap().clone().ok_or_else(|| Error::Timeout("nothing was asked".into()))
    }
}

/// The board and the mouse.
impl ReportPort for Port {
    fn write(&self, data: &[u8]) -> Result<()> {
        let mut s = self.begin(data)?.state.lock().unwrap();
        let mut reply = vec![0u8; if self.name == "board" { 65 } else { 20 }];
        if self.name == "board" {
            drop(s);
            // Measured on the real one, 26 Dec 2026. A sleep this short takes twice as long as asked.
            let until = Instant::now() + Duration::from_micros(600);
            while Instant::now() < until {
                std::hint::spin_loop();
            }
            match data[1] {
                0x82 => {
                    reply[1] = 0x02;
                    reply[2..17].copy_from_slice(b"AULA3-AR32-0304");
                }
                0xB0 => {
                    reply[1] = 0x30;
                    (reply[4 + 0x02], reply[4 + 0x1B], reply[4 + 0x1D]) = (3, 2, 2);
                }
                // Its real answers: two channels for its 12V headers, then three 5V ones. The real one waits for
                // 0xB1 before answering, which comes to the same thing here.
                0x31 => {
                    let (kind, leds) = [(0x10, 1), (0x10, 1), (0x20, 120), (0x21, 120), (0x22, 120)].get(data[2] as usize).copied().unwrap_or((0, 0));
                    (reply[1], reply[2], reply[3], reply[5]) = (0x31, data[2], kind, leds);
                    self.put(reply);
                    return Ok(());
                }
                _ => return Ok(()),
            }
            self.put(reply);
            return Ok(());
        }
        let mut args = data[4..].to_vec();
        args.resize(16, 0);
        reply[..4].copy_from_slice(&data[..4]);
        let out = &mut reply[4..];
        let sector = u16::from_be_bytes([args[0], args[1]]);
        match (data[2], data[3] >> 4) {
            // Which number a feature has: ours are simply 1, 2, and 3.
            (0, 0) => {
                out[0] = match sector {
                    0x2201 => 1,
                    0x8060 => 2,
                    0x8100 => 3,
                    _ => 0,
                }
            }
            (1, 1) => out[1..7].copy_from_slice(&[0, 100, 0xE0, 50, 0x64, 0]),
            (1, 2) => out[1..3].copy_from_slice(&s.dpi.to_be_bytes()),
            (1, 3) => s.dpi = u16::from_be_bytes([args[1], args[2]]),
            (2, 0) => out[0] = 0b1000_1011,
            (2, 1) => out[0] = s.rate_ms,
            (2, 2) => s.rate_ms = args[0],
            (3, 0) => out[..9].copy_from_slice(&[1, 4, 1, 5, 2, 11, 16, 0, 255]),
            (3, 1) => {
                s.mode = args[0];
                if let (1, Some(first)) = (s.mode, s.sectors.get(&1).cloned()) {
                    let at = 3 + first[1] as usize * 2;
                    (s.dpi, s.rate_ms) = (u16::from_le_bytes([first[at], first[at + 1]]), first[0]);
                }
            }
            (3, 2) => out[0] = s.mode,
            (3, 4) => out[1] = 1,
            (3, 5) => match s.sectors.get(&sector) {
                Some(bytes) => {
                    let at = u16::from_be_bytes([args[2], args[3]]) as usize;
                    out.copy_from_slice(&bytes[at..at + 16]);
                }
                None => return self.refuse(data),
            },
            (3, 6) => s.writing = Some((sector, Vec::new())),
            (3, 7) => match &mut s.writing {
                Some((_, bytes)) => bytes.extend(&args),
                None => return self.refuse(data),
            },
            (3, 8) => match s.writing.take() {
                Some((sector, mut bytes)) => {
                    bytes.truncate(255);
                    // A test can ask for one write that goes wrong.
                    if fake().is_some_and(|f| fs::remove_file(f.folder.join("bad-write.txt")).is_ok()) {
                        bytes[7] ^= 0xFF;
                    }
                    s.sectors.insert(sector, bytes);
                }
                None => return self.refuse(data),
            },
            _ => return self.refuse(data),
        }
        drop(s);
        self.put(reply);
        Ok(())
    }

    fn read(&self, _: u32) -> Result<Option<Vec<u8>>> {
        Ok(self.answer.lock().unwrap().take())
    }
}

impl Port {
    fn refuse(&self, data: &[u8]) -> Result<()> {
        let mut reply = vec![0u8; 20];
        reply[..6].copy_from_slice(&[0x11, 0xFF, 0xFF, data[2], data[3], 2]);
        self.put(reply);
        Ok(())
    }
}
