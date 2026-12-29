//! Goes through the whole app without a window: the real pages, with the real code behind them, drawn into memory. Only in
//! a build with `--features try`, never in the one he runs. tests/see_app.sh starts it, on stand-in lights.
//!
//!     desk-control --try window FOLDER    every page, menu, and state, at every size and scaling
//!     desk-control --try panel FOLDER     the panel over the tray icon, the same way
//!     desk-control --try odd FOLDER       the pages in an odd order, quickly, with things left open
//!     desk-control --try names FOLDER     what every control on each page is called
//!     desk-control --try theme FOLDER     the Theme page alone: every theme, colour, and text size
//!     desk-control --try right FOLDER     Running now's right side in every state, for putting beside its drawings
//!     desk-control --try look FOLDER      the Theme page as design/rocker/picker.png has it, for putting beside it
//!
//! Nothing here clicks on the volume, an uninstall, a startup switch, or a button that closes an app: those are the PC's own.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementRoot};
use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType};
use slint::platform::{EventLoopProxy, Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use rocker_theme::Tool;
use slint::{ComponentHandle, Image, LogicalPosition, Model, ModelRc, PhysicalSize, SharedPixelBuffer, SharedString, VecModel};

use crate::{Desk, DeskWindow, EDITOR, T, Theme, Volume, VolumeRow};

#[cfg(feature = "jobs")]
#[path = "private-try-t3.rs"]
mod t3;

// The real taskbar callbacks still cross the worker boundary. Tests hold the reply
// until the waiting state has actually been drawn, without changing Windows.
static BAR: Mutex<(bool, bool, usize)> = Mutex::new((false, false, 0));
static ANSWER: Condvar = Condvar::new();
pub fn bar() -> Option<bool> { Some(BAR.lock().unwrap().0) }

pub fn set_bar(wanted: bool) -> Result<bool, &'static str> {
    let mut b = BAR.lock().unwrap();
    b.2 += 1;
    let (mut b, timeout) = ANSWER.wait_timeout_while(b, Duration::from_secs(16), |b| !b.1).unwrap();
    if timeout.timed_out() { return Err("The test didn’t answer."); }
    b.1 = false;
    if b.2 == 3 { return Err("Another app is using Ctrl+Alt+D."); }
    b.0 = wanted;
    Ok(wanted)
}

type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Line(Mutex<VecDeque<Job>>, Condvar);

thread_local! {
    static WINDOW: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
}

struct Memory {
    line: Arc<Line>,
    since: Instant,
    what: String,
    to: PathBuf,
}

struct Proxy(Arc<Line>);

impl Platform for Memory {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        WINDOW.with(|w| *w.borrow_mut() = Some(window.clone()));
        Ok(window)
    }
    fn duration_since_start(&self) -> Duration {
        self.since.elapsed()
    }
    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Proxy(self.line.clone())))
    }
    /// This is where the app would wait for him. It's walked through instead, and then it closes the way it always does.
    fn run_event_loop(&self) -> Result<(), slint::PlatformError> {
        let ui = EDITOR.with(|e| e.borrow().as_ref().and_then(|e| e.ui.upgrade())).expect("the app makes its window first");
        let window = WINDOW.with(|w| w.borrow().clone()).expect("and this made it");
        let t = Try { ui, window, line: self.line.clone(), to: self.to.clone(), scale: Cell::new(1.0), at: RefCell::default(), bad: Cell::new(0), drawn: Cell::new(0) };
        match self.what.as_str() {
            "panel" => t.panel(),
            "quick" | "quick-tray" => t.quick(),
            "names" => t.names(),
            "odd" => t.odd(),
            "plain" if !desk_control::PRIVATE_BUILD => t.public_tools(),
            "plain" => t.plain(),
            "theme" => {
                *t.at.borrow_mut() = "1240x640-100".into();
                t.size((1240, 640), 1.0);
                t.theme();
            }
            "look" => t.look(),
            "right" => t.right(),
            _ => t.window(),
        }
        println!("{} pictures, {} wrong", t.drawn.get(), t.bad.get());
        Ok(())
    }
}

impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), slint::EventLoopError> {
        Ok(())
    }
    fn invoke_from_event_loop(&self, job: Job) -> Result<(), slint::EventLoopError> {
        self.0.0.lock().unwrap().push_back(job);
        self.0.1.notify_all();
        Ok(())
    }
}

/// Before the window is made, in place of the real screen.
pub fn begin(what: &str, to: &Path) {
    let memory = Memory { line: Arc::default(), since: Instant::now(), what: what.into(), to: to.into() };
    slint::platform::set_platform(Box::new(memory)).expect("nothing else has asked for one");
}

/// The window's size in real pixels, and Windows' scaling. The window is never smaller than 1240 by 591 of its own, unless
/// the screen is.
const SIZES: [(u32, u32, f32); 10] = [
    (1240, 591, 1.0),
    (1416, 640, 1.0),
    (1920, 1080, 1.0),
    (1920, 1080, 1.5),
    (2560, 1440, 1.0),
    (2560, 1440, 1.5),
    (2560, 1440, 2.0),
    // Long and low, and narrow and tall, which is how a window ends up beside another.
    (2560, 640, 1.0),
    (1240, 1400, 1.0),
    // All the room there is on a small laptop: 1366 by 768 at 125%, less the taskbar.
    (1366, 710, 1.25),
];

/// Where something is: x, y, width, and height.
type Spot = (f32, f32, f32, f32);

struct Try {
    ui: DeskWindow,
    window: Rc<MinimalSoftwareWindow>,
    line: Arc<Line>,
    to: PathBuf,
    scale: Cell<f32>,
    /// What the pictures of this size are called.
    at: RefCell<String>,
    bad: Cell<usize>,
    drawn: Cell<usize>,
}

impl Try {
    fn settle(&self) {
        for _ in 0..3 {
            loop {
                let job = self.line.0.lock().unwrap().pop_front();
                let Some(job) = job else { break };
                job();
            }
            slint::platform::update_timers_and_animations();
        }
    }

    fn wait(&self, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            self.settle();
            let jobs = self.line.0.lock().unwrap();
            if jobs.is_empty() {
                drop(self.line.1.wait_timeout(jobs, Duration::from_millis(10)).unwrap());
            }
        }
        self.settle();
    }

    fn until(&self, what: &str, seconds: u64, done: impl Fn(&Try) -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(seconds);
        while Instant::now() < end {
            self.wait(20);
            if done(self) {
                return true;
            }
        }
        self.wrong(&format!("it never came: {what}"));
        false
    }

    fn wrong(&self, what: &str) {
        println!("FAIL {} {what}", self.at.borrow());
        self.bad.set(self.bad.get() + 1);
    }

    fn size(&self, (w, h): (u32, u32), scale: f32) {
        self.scale.set(scale);
        self.window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: scale });
        if !self.ui.global::<Desk>().get_panel_only() {
            crate::panel::allow(&self.ui, w as f32 / scale, h as f32 / scale);
        }
        self.window.set_size(PhysicalSize::new(w, h));
        self.settle();
        self.ui.invoke_scale();
        self.settle();
    }

    /// How big the letters are at each size, worked out by hand from what the page and the list need. The page takes 1190 by
    /// 591. The list takes 176 with its names, from 1270 wide, and otherwise 50.
    fn letters(&self, (w, h): (u32, u32), scale: f32) {
        let want = match (w, h, (scale * 100.0) as u32) {
            (1240, 591, 100) | (1416, 640, 100) | (2560, 640, 100) | (1240, 1400, 100) => 14.0,
            (1920, 1080, 150) | (2560, 1440, 200) => 13.12, // 1280 of the 1366 it takes
            (1366, 710, 125) => 12.34,                     // 1092.8 of the 1240
            _ => return,
        };
        let is = self.ui.global::<crate::T>().get_rem();
        if (is - want).abs() > 0.02 {
            self.wrong(&format!("the letters are {is:.2}, and not {want}"));
        }
    }

    fn point(&self, x: f32, y: f32) {
        self.window.dispatch_event(WindowEvent::PointerMoved { position: LogicalPosition::new(x, y) });
        self.settle();
    }

    fn click(&self, (x, y, w, h): Spot) {
        let position = LogicalPosition::new(x + w / 2.0, y + h / 2.0);
        self.point(position.x, position.y);
        self.window.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
        self.settle();
        self.window.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
        self.settle();
    }

    fn key(&self, key: impl Into<SharedString>) {
        let text = key.into();
        self.window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        self.window.dispatch_event(WindowEvent::KeyReleased { text });
        self.settle();
    }

    fn type_in(&self, text: &str) {
        text.chars().for_each(|c| self.key(c));
    }

    /// Every control: its kind, its name, and where it is.
    fn controls(&self) -> Vec<(AccessibleRole, String, Spot)> {
        let all = self.ui.root_element().query_descendants().match_predicate(|e| is_control(e.accessible_role())).find_all();
        all.iter().map(|e| (e.accessible_role().unwrap(), e.accessible_label().unwrap_or_default().to_string(), spot(e))).filter(|(_, _, s)| s.2 > 0.0 && s.3 > 0.0).collect()
    }

    fn has(&self, name: &str) -> Option<Spot> {
        self.controls().into_iter().find(|(_, n, _)| n == name).map(|c| c.2)
    }

    /// Click the control with this name. It says so when there isn't one.
    fn press(&self, name: &str) -> bool {
        match self.has(name) {
            Some(spot) => {
                self.click(spot);
                true
            }
            None => {
                self.wrong(&format!("nothing is called \"{name}\""));
                false
            }
        }
    }

    fn tab(&self, n: i32) {
        self.ui.global::<Desk>().invoke_top_picked(n);
        self.settle();
    }

    /// Take its picture, and say what a person would trip over.
    fn keep(&self, name: &str) {
        self.picture_of(name, true);
    }

    fn picture_of(&self, name: &str, check: bool) {
        self.settle();
        let size = self.window.size();
        let to = self.to.join(format!("{name}-{}.png", self.at.borrow()));
        let mut picture = vec![PremultipliedRgbaColor::default(); (size.width * size.height) as usize];
        self.window.request_redraw();
        self.window.draw_if_needed(|r| {
            r.render(&mut picture, size.width as usize);
        });
        let rgb: Vec<u8> = picture.iter().flat_map(|p| [p.red, p.green, p.blue]).collect();
        std::fs::create_dir_all(&self.to).unwrap();
        let mut file = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(to).unwrap()), size.width, size.height);
        file.set_color(png::ColorType::Rgb);
        file.set_depth(png::BitDepth::Eight);
        file.write_header().unwrap().write_image_data(&rgb).unwrap();
        self.drawn.set(self.drawn.get() + 1);
        let logical = size.to_logical(self.scale.get());
        if !check {
            return;
        }
        for what in problems(&self.ui, logical.width, logical.height).iter().take(8) {
            self.wrong(&format!("{name}: {what}"));
        }
    }

    /// All of them, or the ones named in TRY_SIZES by their number, so that they can go in a few short runs.
    fn sizes(&self) -> impl Iterator<Item = (u32, u32, f32)> {
        let only: Vec<usize> = std::env::var("TRY_SIZES").unwrap_or_default().split(',').filter_map(|n| n.parse().ok()).collect();
        SIZES.into_iter().enumerate().filter(move |(n, _)| only.is_empty() || only.contains(n)).map(|(_, size)| size).inspect(|(w, h, scale)| *self.at.borrow_mut() = format!("{w}x{h}-{}", (scale * 100.0) as u32))
    }

    fn names(&self) {
        *self.at.borrow_mut() = "names".into();
        self.size((1416, 640), 1.0);
        for tab in 0..5 {
            self.tab(tab);
            self.wait(4000);
            println!("--- tab {tab}");
            self.controls().iter().for_each(|(role, name, (x, y, w, h))| println!("{role:?} \"{name}\" {x:.0},{y:.0} {w:.0}x{h:.0}"));
            self.keep(&tab.to_string());
        }
    }

    fn public_tools(&self) {
        let desk = self.ui.global::<Desk>();
        if desk.get_top() != 1 { self.wrong("the public window didn't start on Running now"); }
        for (w, h, scale) in self.sizes() {
            self.size((w, h), scale);
            self.wait(300);
            for (tab, label) in [(1, "Running now"), (2, "Storage"), (3, "Installed apps"), (1, "Running now")] {
                if self.press(label) && desk.get_top() != tab { self.wrong(&format!("couldn't open {label}")); }
            }
            self.press("Settings");
            self.press("Shortcuts");
            for label in ["Lights and mouse", "Theme", "Jobs", "Colour match", "Open Running now instead of Task Manager"] {
                if self.has(label).is_some() { self.wrong(&format!("unexpected public control: {label}")); }
            }
            for label in ["Search with a shortcut", "Open clipboard history"] {
                if self.has(label).is_none() { self.wrong(&format!("missing shortcut: {label}")); }
            }
            self.keep("public-shortcuts");
            self.escape();
            self.press("Startup");
            if desk.get_top() != 3 { self.wrong("Startup didn't open Installed apps"); }
            self.tab(1);
        }
    }

    /// With the Installed apps page off: it isn't in the list, and Startup still opens Rocker's own.
    fn plain(&self) {
        for (w, h, scale) in self.sizes() {
            self.size((w, h), scale);
            self.letters((w, h), scale);
            self.wait(300);
            for (tab, name) in ["desk", "pc", "disk"].iter().enumerate() {
                self.tab(tab as i32);
                self.wait(400);
                self.keep(&format!("plain-{name}"));
                if self.has("Installed apps").is_some() {
                    self.wrong("there's an Apps tab, and it's switched off");
                }
            }
            self.tab(1);
            self.until("the list of what's running", 5, |t| t.has("Hold to end").is_some());
            self.press("Startup");
            if self.ui.global::<Desk>().get_top() != 3 || self.ui.global::<crate::Apps>().get_tab() != 3 {
                self.wrong("Startup didn't open Rocker's own Startup apps");
            }
            self.keep("plain-startup");
        }
    }

    fn window(&self) {
        for (w, h, scale) in self.sizes() {
            self.size((w, h), scale);
            self.wait(300);
            self.desk();
            self.this_pc();
            self.disk();
            self.apps();
            self.theme();
            self.tab(0);
        }
    }

    /// The first control whose name starts like this.
    fn press_like(&self, starts: &str) -> bool {
        let spot = self.controls().into_iter().find(|(_, n, _)| n.starts_with(starts)).map(|c| c.2);
        match spot {
            Some(spot) => self.click(spot),
            None => self.wrong(&format!("nothing's name starts with \"{starts}\"")),
        }
        spot.is_some()
    }

    fn escape(&self) {
        self.key(Key::Escape);
    }

    /// While the microphones are muted, their icon can't be switched off. Nothing here can reach a real one.
    fn keep_mute(&self) {
        const SWITCH: &str = "Mic controls and tray icon";
        let desk = self.ui.global::<Desk>();
        let muted = desk_control::fake::folder().expect("only in a test").join("mic-muted.txt");
        if !(self.press("Settings") && self.press("General") && self.press_like(SWITCH)) {
            return self.escape();
        }
        let on = desk.get_mic();
        std::fs::write(&muted, "muted yes\n").expect("the test's own folder");
        self.press_like(SWITCH);
        if !on || !desk.get_mic() || desk.get_message().is_empty() {
            self.wrong("the microphone icon can be switched off while they're muted, or it doesn't say why not");
        }
        self.point(1.0, 1.0);
        self.keep("desk-setup-muted");
        desk.set_message("".into());
        std::fs::remove_file(muted).expect("the test's own folder");
        self.press_like(SWITCH);
        if desk.get_mic() {
            self.wrong("the microphone icon can't be switched off");
        }
        self.escape();
    }

    fn setup(&self, page: &str) {
        for tab in ["General", "Colour match", "Shortcuts", "About"] {
            if self.press("Settings") && self.press(tab) {
                self.point(1.0, 1.0);
                self.keep(&format!("{page}-setup-{}", &tab[..5].trim().to_lowercase()));
                // Another program has Alt+Space, so the switch has to say the one that works.
                if tab == "Shortcuts" && page == "desk" {
                    let desk = self.ui.global::<Desk>();
                    let was = desk.get_search_words();
                    desk.set_search_words("Ctrl+Alt+Space".into());
                    self.wait(40);
                    if desk.get_search() && self.has("Search with Ctrl+Alt+Space").is_none() {
                        self.wrong("the search's switch doesn't say the shortcut that works");
                    }
                    self.keep("desk-setup-taken");
                    desk.set_search_words(was);
                }
            }
            self.escape();
        }
    }

    /// Something typed in the search box on this page, then something that isn't there, then nothing again.
    fn find(&self, page: &str, box_name: &str, text: &str) {
        for (what, text) in [("find", text), ("nofind", "zzqx")] {
            if self.press(box_name) {
                self.type_in(text);
                self.wait(150);
                self.keep(&format!("{page}-{what}"));
                self.escape();
                self.wait(60);
            }
        }
    }

    fn desk(&self) {
        self.tab(0);
        self.keep("desk");
        self.setup("desk");
        self.keep_mute();
        for (name, what) in [("Edit looks", "looks"), ("Save look", "save")] {
            self.press(name);
            self.keep(&format!("desk-{what}"));
            self.escape();
        }
        for name in ["Keyboard", "Mousemat", "Motherboard", "Mouse"] {
            self.press(name);
            self.wait(60);
            self.keep(&format!("desk-{}", name.to_lowercase()));
        }
        // Unplugged, all of them, and back.
        let gone = desk_control::fake::folder().unwrap().join("gone.txt");
        self.press("Whole desk");
        std::fs::write(&gone, "keyboard mousemat board mouse").unwrap();
        self.wait(3500);
        self.keep("desk-gone");
        std::fs::write(&gone, "").unwrap();
    }

    fn this_pc(&self) {
        self.tab(1);
        self.until("the list of what's running", 5, |t| t.has("Hold to end").is_some());
        self.wait(400);
        self.keep("pc");
        for tab in ["Processor", "Graphics card", "File activity", "Memory"] {
            self.press_like(tab);
            self.wait(80);
            self.keep(&format!("pc-{}", tab[..5].to_lowercase()));
        }
        for range in ["Minute", "Day", "Hour"] {
            self.press(range);
            self.wait(80);
            self.keep(&format!("pc-{}", range.to_lowercase()));
        }
        // In a tall window the made-up list fits on one page.
        if self.has("Next").is_some() {
            self.press("Next");
            self.wait(80);
            self.keep("pc-next");
            self.press("Back");
        }
        self.moment();
        self.hold();
        self.low();
        self.find("pc", "Find an app", "t3");
        self.press("Run");
        self.keep("pc-run");
        self.escape();
        self.press_like("\u{25cf} Alerts");
        self.wait(80);
        self.keep("pc-watch");
        self.escape();
        self.wait(80);
        self.setup("pc");
    }

    /// Everything written down about ending something, since the last time this was asked.
    fn ends(&self, from: &Cell<usize>) -> Vec<String> {
        let log = desk_control::fake::folder().expect("only in a test").join("sent.log");
        let all: Vec<String> = std::fs::read_to_string(log).unwrap_or_default().lines().filter(|l| l.contains("pc end ")).map(String::from).collect();
        all[from.replace(all.len()).min(all.len())..].to_vec()
    }

    /// Holding is for one thing, and for nothing that takes its place. A screen reader is asked instead. All on stand-ins.
    fn hold(&self) {
        let pc = self.ui.global::<crate::Pc>();
        let from = Cell::new(0);
        self.ends(&from);
        // Written out from pc/fixture.rs and not read off the page, so a wrong one can't agree with itself: Steam's one
        // process, and Firefox's fifteen by part, each with when it started.
        let born = 134_427_456_000_000_000_i64;
        let steam = format!("pc end {}:{born}", u32::MAX - 4 * 256);
        let parts = [9_i64, 1, 1, 1, 1, 2].into_iter().flat_map(|count| (0..count).map(move |n| born + n * 7 % count * 11 * 600_000_000));
        let firefox: Vec<String> = parts.enumerate().map(|(i, born)| format!("{}:{born}", u32::MAX - 3 * 256 - i as u32)).collect();
        let firefox = format!("pc end {}", firefox.join(" "));
        let choose = |name: &str| {
            pc.invoke_chosen(name.into());
            self.until(&format!("{name} on the right"), 5, |_| pc.get_title() == name);
        };
        let down = |t: &Try| {
            let (x, y, w, h) = t.has("Hold to end")?;
            let position = LogicalPosition::new(x + w / 2.0, y + h / 2.0);
            t.point(position.x, position.y);
            t.window.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
            t.settle();
            Some(position)
        };
        let up = |t: &Try, position| {
            t.window.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
            t.settle();
        };
        choose("Firefox");
        let Some(at) = down(self) else { return self.wrong("there's nothing to hold") };
        self.wait(300);
        choose("Steam");
        self.wait(1500);
        up(self, at);
        let ended = self.ends(&from);
        if !ended.is_empty() {
            self.wrong(&format!("he held on Firefox, went to Steam, and this ended: {ended:?}"));
        }
        // Held to the end, it's that app and nothing else, by number and birth.
        choose("Steam");
        let Some(at) = down(self) else { return self.wrong("there's nothing to hold") };
        self.wait(1400);
        up(self, at);
        self.wait(200);
        let ended = self.ends(&from);
        if ended != [steam.as_str()] {
            self.wrong(&format!("holding on Steam should end exactly {steam}, once: {ended:?}"));
        }
        // A screen reader presses it, and is asked first.
        choose("Firefox");
        let press = || {
            let all = self.ui.root_element().query_descendants().match_predicate(|e| e.accessible_label().is_some_and(|l| l == "Hold to end")).find_all();
            all.iter().for_each(|e| e.invoke_accessible_default_action());
            self.settle();
        };
        press();
        self.keep("pc-asked");
        if !self.press("Leave it open") || !self.ends(&from).is_empty() {
            self.wrong("it wasn't asked first");
        }
        press();
        choose("Steam");
        if self.has("End it").is_some() {
            self.wrong("it still asks about an app that isn't there any more");
        }
        choose("Firefox");
        press();
        self.press("End it");
        self.wait(200);
        let ended = self.ends(&from);
        if ended != [firefox.as_str()] {
            self.wrong(&format!("saying yes should end exactly {firefox}, once: {ended:?}"));
        }
        self.ui.global::<crate::Pc>().invoke_said_done();
        self.wait(100);
    }

    /// Every state of the right side, at the two sizes it was drawn in, and the smaller one at 200%. see_app.sh stages the
    /// jobs, and with STAGE=leak an app that keeps growing.
    fn right(&self) {
        let pc = self.ui.global::<crate::Pc>();
        let refuse = desk_control::fake::folder().expect("only in a test").join("refuse.txt");
        let shows = |name: &str| self.until(&format!("{name} on the right"), 6, |_| pc.get_title().starts_with(name));
        let choose = |name: &str| {
            pc.invoke_chosen(name.into());
            shows(name)
        };
        // Its accessible name starts with the row's own.
        let open = |name: &str| self.press_like(name) && shows(name.trim_end_matches(','));
        let ask = || {
            let all = self.ui.root_element().query_descendants().match_predicate(|e| e.accessible_label().is_some_and(|l| l == "Hold to end")).find_all();
            all.iter().for_each(|e| e.invoke_accessible_default_action());
            self.settle();
        };
        for (w, h, scale) in [(1416, 640, 1.0), (1240, 591, 1.0), (2480, 1182, 2.0)] {
            *self.at.borrow_mut() = format!("{w}x{h}-{}", (scale * 100.0) as u32);
            self.size((w, h), scale);
            self.tab(1);
            self.until("the list of what's running", 5, |t| t.has("Hold to end").is_some());
            if std::env::var("STAGE").is_ok_and(|s| s == "leak") {
                choose("Discord");
                self.until("that it keeps growing", 15, |_| pc.get_growing());
                self.keep("growing");
                continue;
            }
            choose("Firefox");
            self.keep("app");
            ask();
            self.keep("asked");
            self.press("Leave it open");
            open("Tabs and extensions,");
            self.keep("part");
            self.press_like("Opened ");
            self.until("one process", 5, |_| pc.get_has_details());
            self.keep("one");
            self.press("Details");
            shows("Details");
            self.keep("details");
            choose("Windows");
            self.keep("windows");
            choose(desk_control::pc::SHARED);
            self.keep("shared");
            choose("Firefox");
            let share = pc.get_share();
            pc.set_share(0.3);
            self.wait(60);
            self.keep("app-low");
            ask();
            self.keep("asked-low");
            self.press("Leave it open");
            pc.set_share(share);
            // Everything he can be told when it doesn't work.
            std::fs::write(&refuse, "admin any\n").expect("the test's own folder");
            ask();
            self.press("End it");
            self.until("that it needs an administrator", 5, |_| pc.get_admin());
            self.keep("failed");
            // The administrator's copy can't end it either. If it could, there'd be nothing left to say once he picks Steam.
            std::fs::write(&refuse, "failed any Access is denied\n").expect("the test's own folder");
            pc.invoke_do("admin".into());
            self.until("that an administrator couldn't end it", 5, |_| !pc.get_admin());
            self.wait(300);
            choose("Steam");
            // The message about Firefox is still in the strip, and its cross isn't the button that closes Steam.
            self.until("the message about Firefox in the strip", 5, |t| t.has("Close this message").is_some());
            // At the next size it's still asking, so it has "Show window" there instead.
            if !pc.get_asks() {
                self.press("Close");
            }
            self.until("that it's still open", 8, |_| pc.get_asks());
            self.keep("asks");
            let _ = std::fs::remove_file(&refuse);
            pc.invoke_said_done();
            choose("T3 Code");
            if !self.until("the jobs", 8, |t| t.controls().iter().any(|c| c.1.starts_with("Texture atlas"))) {
                continue;
            }
            self.keep("agents");
            open("Texture atlas");
            self.keep("job");
            self.press("Stop job");
            self.keep("stop");
            pc.set_share(0.3);
            self.wait(60);
            self.keep("stop-low");
            pc.set_share(share);
            self.press("Leave it running");
            pc.invoke_back();
            shows("T3 Code");
        }
    }

    /// The lower part as small as it goes: everything on the right can still be reached.
    fn low(&self) {
        let pc = self.ui.global::<crate::Pc>();
        let was = pc.get_share();
        pc.set_share(0.3);
        pc.invoke_chosen("Firefox".into());
        self.until("Firefox on the right", 5, |_| pc.get_title() == "Firefox");
        self.wait(100);
        self.keep("pc-low");
        let height = self.window.size().to_logical(self.scale.get()).height;
        let on_screen = |t: &Try| t.controls().into_iter().find(|(_, n, s)| n.starts_with("Tabs and extensions,") && s.1 + s.3 <= height + 1.0);
        if let Some((x, y, _, _)) = self.has("Hold to end") {
            let position = LogicalPosition::new(x + 200.0, y + 5.0);
            for _ in 0..12 {
                if on_screen(self).is_some() {
                    break;
                }
                self.window.dispatch_event(WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: -60.0 });
                self.settle();
            }
        }
        self.keep("pc-low-end");
        match on_screen(self) {
            None => self.wrong("Firefox's parts can't be reached"),
            Some((_, _, spot)) => {
                self.click(spot);
                self.until("one part, from the smallest pane", 5, |_| pc.get_title() == "Tabs and extensions");
            }
        }
        pc.invoke_back();
        pc.set_share(was);
        self.wait(100);
    }

    /// A click on the picture shows what was open then, the arrow keys go along it, and there are two ways back. Holding Ctrl
    /// says that the list is held.
    fn moment(&self) {
        let pc = self.ui.global::<crate::Pc>();
        let Some((x, y, w, h)) = self.has("Look back") else { return self.wrong("the picture can't be looked back on") };
        self.click((x + w * 0.55, y + h * 0.5, 1.0, 1.0));
        if !self.until("what was open then", 5, |t| t.has("Back to now").is_some() && t.ui.global::<crate::Pc>().get_then_rows().row_count() > 0) {
            return;
        }
        self.keep("pc-moment");
        let (time, place) = (pc.get_then_time(), pc.get_then_place());
        if !(0.45..0.65).contains(&place) {
            self.wrong(&format!("the line is at {place:.2}, and he clicked at 0.55"));
        }
        self.key(Key::LeftArrow);
        self.until("the moment before", 5, |t| t.ui.global::<crate::Pc>().get_then_time() != time);
        self.escape();
        self.until("now again, after Esc", 5, |t| !t.ui.global::<crate::Pc>().get_then_on());
        self.click((x + w * 0.8, y + h * 0.5, 1.0, 1.0));
        self.until("another moment", 5, |t| t.has("Back to now").is_some());
        self.press("Back to now");
        self.until("now again", 5, |t| !t.ui.global::<crate::Pc>().get_then_on());

        let ctrl = desk_control::fake::folder().expect("only in a test").join("ctrl.txt");
        std::fs::write(&ctrl, "").expect("the test's own folder");
        self.until("the sign that it's held", 8, |t| t.ui.global::<crate::Pc>().get_held());
        self.keep("pc-held");
        std::fs::remove_file(ctrl).expect("the test's own folder");
        self.until("the sign to go", 8, |t| !t.ui.global::<crate::Pc>().get_held());
    }

    fn disk(&self) {
        self.tab(2);
        self.until("the list of folders", 10, |t| t.controls().iter().any(|c| c.0 == AccessibleRole::ListItem));
        self.keep("disk");
        self.press_like("Shrank");
        self.wait(80);
        self.keep("disk-shrank");
        self.press_like("Biggest folders");
        self.wait(80);
        self.keep("disk-biggest");
        self.press_like("Grew");
        self.key(Key::DownArrow);
        self.wait(80);
        self.keep("disk-second");
        self.find("disk", "Find a folder", "temp");
        self.press_like("Biggest files");
        self.wait(80);
        self.keep("disk-files");
        self.press_like("Grew");
        self.wait(80);
    }

    fn apps(&self) {
        self.tab(3);
        self.until("the list of apps", 10, |t| t.controls().iter().any(|c| c.0 == AccessibleRole::ListItem));
        self.wait(400);
        self.keep("apps");
        for tab in ["Not opened", "Windows can't say", "Startup apps", "All"] {
            self.press_like(tab);
            self.wait(80);
            self.keep(&format!("apps-{}", tab.split(' ').next().unwrap().to_lowercase()));
        }
        self.key(Key::DownArrow);
        self.key(Key::DownArrow);
        self.wait(80);
        self.keep("apps-third");
        self.find("apps", "Find an app", "micro");
    }

    /// The Theme page: each theme, each colour, light and dark, each text size, and the lights that follow the accent. It
    /// ends the way it began, so the pages after it are as they were.
    fn theme(&self) {
        use rocker_theme::{Rgb, THEMES, palette};
        const FOLLOW: &str = "Keyboard and mousemat lights follow the accent";
        let (theme, t, desk) = (self.ui.global::<Theme>(), self.ui.global::<T>(), self.ui.global::<Desk>());
        let rgb = |c: slint::Color| Rgb(c.red(), c.green(), c.blue());
        let size = self.window.size();
        self.tab(4);
        // What it starts in, which a walk in another theme or text size sets, to put back at the end.
        let began = (theme.get_chosen() as usize, theme.get_mode() as usize, theme.get_text() as usize);
        self.wait(300);
        self.keep("theme");
        // Each theme recolours the window at once, and the page marks the one that's on.
        for n in [1, 2, 3, 4, 0] {
            let ours = &THEMES[n];
            self.press(ours.name);
            self.wait(60);
            let want = palette(ours.background, ours.accent, t.get_dark());
            if theme.get_chosen() != n as i32 || rgb(t.get_panel()) != want.panel || rgb(t.get_hot()) != want.hot {
                self.wrong(&format!("{} was picked, and the window isn't in its colours", ours.name));
            }
            self.keep(&format!("theme-{}", ours.id));
        }
        self.press("Light");
        self.wait(60);
        if t.get_dark() || !theme.get_light() {
            self.wrong("Light was picked, and the window is still dark");
        }
        self.keep("theme-light");
        self.press("Same as Windows");
        self.wait(60);
        self.keep("theme-windows");
        self.press("Dark");
        self.wait(60);
        if !t.get_dark() {
            self.wrong("Dark was picked, and the window is still light");
        }
        // A colour changed on one of ours makes it his own.
        self.press("Accent 3");
        self.press("Background 4");
        self.wait(60);
        if theme.get_chosen() != THEMES.len() as i32 || rgb(theme.get_accent()) != THEMES[2].accent || rgb(theme.get_background()) != THEMES[3].background {
            self.wrong("two colours were picked, and it isn't his own theme with those two");
        }
        self.keep("theme-own");
        // Typed, then pointed at on the field, then something that isn't a colour.
        if self.press_like("Accent #") && self.press("Accent colour") {
            self.type_in("#3FA7D6");
            self.key(Key::Return);
            self.wait(60);
            if rgb(theme.get_accent()) != Rgb(0x3F, 0xA7, 0xD6) || rgb(t.get_hot()) != palette(THEMES[3].background, Rgb(0x3F, 0xA7, 0xD6), true).hot {
                self.wrong("#3FA7D6 was typed for the accent, and that isn't the accent");
            }
            self.press("Colour");
            self.wait(60);
            if rgb(theme.get_accent()) == Rgb(0x3F, 0xA7, 0xD6) || theme.get_picking() != 2 || desk.get_undo_name().is_empty() {
                self.wrong("the middle of the colour field was pressed, and the accent didn't change, the field closed, or Undo has nothing");
            }
            self.keep("theme-field");
            if self.press("Accent colour") {
                self.type_in("teal");
                self.key(Key::Return);
                if !desk.get_message_bad() || self.has("Close").is_none() {
                    self.wrong("\"teal\" was typed for a colour, and nothing on the page said it isn't one");
                }
                self.keep("theme-notacolour");
                desk.set_message("".into());
            }
            self.escape();
            if theme.get_picking() != 0 {
                self.wrong("Escape left the colour field open");
            }
        }
        if self.press_like("Background #") {
            self.wait(60);
            self.keep("theme-field-background");
            self.escape();
        }
        // The lights take the accent, and get back what they had. The walk through the first page unplugs them all, and
        // they're only looked for again while that page is showing.
        self.tab(0);
        self.until("the keyboard and the mousemat, plugged in", 10, |t| t.ui.global::<Desk>().get_devices().iter().take(2).all(|d| !d.gone));
        self.tab(4);
        self.wait(80);
        let keyboard = || desk.get_devices().row_data(0).map(|d| rgb(d.first));
        let (had, light) = (keyboard(), rocker_theme::now().colours.light);
        self.press(FOLLOW);
        self.wait(500);
        if !theme.get_lights() || keyboard() != Some(light) {
            self.wrong(&format!("the lights were told to follow the accent, and the keyboard is {:?}, not {light}", keyboard()));
        }
        self.keep("theme-lights");
        self.press("Accent 2");
        self.wait(500);
        if keyboard() != Some(rocker_theme::now().colours.light) || keyboard() == Some(light) {
            self.wrong("the accent changed while the lights follow it, and the keyboard didn't");
        }
        self.press(FOLLOW);
        self.wait(500);
        if theme.get_lights() || keyboard() != had {
            self.wrong(&format!("the lights stopped following, and the keyboard is {:?}, not the {had:?} it had", keyboard()));
        }
        // Bigger words, in a window that grows to hold them.
        // It grows from the size it has by as much as the words did, and never to less than the window's smallest.
        let mut before = (self.window.size(), t.get_text());
        // The window grows with the words, so the letters do by exactly as much, whatever they were made smaller by.
        let letters = t.get_rem() / t.get_text();
        for (name, by) in [("Large", 16.0 / 14.0), ("Largest", 18.0 / 14.0), ("Normal", 1.0)] {
            self.press(name);
            self.wait(80);
            let (now, rem) = (self.window.size(), t.get_rem());
            let want = |had: u32, least: f32| (had as f32 * by / before.1).max(least * self.window.scale_factor());
            let grown = (want(before.0.width, self.ui.get_least_wide()) - now.width as f32).abs() < 2.0 && (want(before.0.height, self.ui.get_least_tall()) - now.height as f32).abs() < 2.0;
            before = (now, by);
            if (t.get_text() - by).abs() > 0.001 || !grown {
                self.wrong(&format!("{name} was picked: the words are {} times and the window is {}x{}", t.get_text(), now.width, now.height));
            }
            if (rem - letters * by).abs() > 0.05 {
                self.wrong(&format!("{name} was picked: the letters are {rem:.2}, and not {:.2}", letters * by));
            }
            println!("{} text {name}: window {}x{}, rem {rem:.2}", self.at.borrow(), now.width, now.height);
            self.keep(&format!("theme-{}", name.to_lowercase()));
            if name == "Largest" {
                // Every other page has to hold the biggest words too.
                for (tab, page) in ["desk", "pc", "disk", "apps"].iter().enumerate() {
                    self.tab(tab as i32);
                    self.wait(500);
                    self.keep(&format!("{page}-largest"));
                }
                self.tab(4);
                self.wait(80);
            }
        }
        self.window.set_size(size);
        self.settle();
        // Undo takes back one change, and the first theme puts the rest back.
        self.press("Guitar amp");
        desk.invoke_undo();
        self.wait(60);
        if theme.get_chosen() != THEMES.len() as i32 {
            self.wrong("Undo didn't take back the theme that was just picked");
        }
        self.press(THEMES[0].name);
        self.wait(700);
        let file = std::fs::read_to_string(desk_control::fake::folder().expect("only in a test").join("settings.json")).unwrap_or_default();
        if file.contains("\"guitar-amp\"") || !file.contains("\"theme\"") {
            self.wrong("the settings file doesn't have the theme as it was left");
        }
        if let Some(ours) = THEMES.get(began.0) {
            self.press(ours.name);
        }
        self.press(["Dark", "Light", "Same as Windows"][began.1]);
        self.press(["Normal", "Large", "Largest"][began.2]);
        self.wait(80);
        self.window.set_size(size);
        self.settle();
    }

    /// The two pictures in design/rocker/picker.png, at its size: Stage light in dark, and Drum machine in light.
    fn look(&self) {
        // Twice the size, as the mockup is drawn.
        *self.at.borrow_mut() = "1240x720".into();
        self.size((2480, 1440), 2.0);
        self.tab(4);
        self.wait(1500);
        self.press("Stage light");
        // The picture has the lights following the accent. These are the stand-ins.
        if !self.ui.global::<Theme>().get_lights() {
            self.press("Keyboard and mousemat lights follow the accent");
        }
        self.wait(600);
        self.point(1.0, 700.0);
        self.keep("look-stage-light-dark");
        self.press("Drum machine");
        self.press("Light");
        self.wait(600);
        self.point(1.0, 700.0);
        self.keep("look-drum-machine-light");
        // And each of the five on the first page, for the name and the colours everywhere else.
        self.press("Dark");
        for ours in &rocker_theme::THEMES {
            self.tab(4);
            self.press(ours.name);
            self.tab(0);
            self.wait(300);
            self.keep(&format!("look-desk-{}", ours.id));
        }
    }

    /// What nobody means to do: every page over and over, quickly, with things left open and half typed, and the window
    /// changing size underneath.
    fn odd(&self) {
        self.size((1416, 640), 1.0);
        *self.at.borrow_mut() = "odd".into();
        for n in 0..60 {
            self.tab([0, 1, 4, 2, 3, 1, 3, 4, 0, 2][n % 10]);
            if n % 4 == 0 && self.ui.global::<Desk>().get_top() == 4 {
                self.press_like("Accent #");
            }
            if n % 3 == 0 {
                self.wait(40);
            }
            if n % 7 == 0 && self.ui.global::<Desk>().get_top() < 2 {
                self.press("Settings");
            }
            if n % 5 == 0 && self.ui.global::<Desk>().get_top() == 3 {
                self.press_like("Find an app");
                self.type_in("mi");
            }
            if n % 11 == 0 {
                self.size([(1240, 591), (2560, 1440), (1416, 640)][n % 3], 1.0);
            }
        }
        self.size((1416, 640), 1.0);
        for (tab, name) in ["desk", "pc", "disk", "apps", "theme"].iter().enumerate() {
            self.tab(tab as i32);
            self.wait(600);
            self.keep(&format!("{name}-after"));
        }
        // Left as he might leave it: a panel open, and half a word in a search box.
        self.tab(1);
        self.press("Settings");
    }

    fn switch_bar(&self, waiting: &str, expected: bool, fail: bool) {
        let d = self.ui.global::<Desk>();
        let before = BAR.lock().unwrap().2;
        let at = self.ui.window().position();
        let page = d.get_top();
        let Some((_, _, target)) = self.controls().into_iter().rev().find(|(_, label, _)| label.starts_with("Rocker’s taskbar, ")) else {
            return self.wrong("no taskbar switch");
        };
        self.click(target);
        if !d.get_dock_busy() { self.wrong("missing handover state"); }
        self.click(target);
        self.keep(waiting);
        BAR.lock().unwrap().1 = true;
        ANSWER.notify_all();
        self.until("taskbar reply", 3, |_| !d.get_dock_busy());
        if d.get_dock_enabled() != expected || BAR.lock().unwrap().2 != before + 1 {
            self.wrong("wrong taskbar or a second request while busy");
        }
        if d.get_top() != page || self.ui.window().position() != at || !self.ui.window().is_visible() {
            self.wrong("a taskbar change navigated, moved, or hid Rocker");
        }
        if fail != d.get_dock_error().contains("Ctrl+Alt+D. Windows’ taskbar is on.") {
            self.wrong("the taskbar error didn’t match the current state");
        }
    }

    fn check_bar(&self) {
        let d = self.ui.global::<Desk>();
        let visible = self.controls().iter().any(|(_, label, _)| label.starts_with("Rocker’s taskbar"));
        if visible != d.get_dock_available() || (d.get_taskbar_height() > 0.) != d.get_dock_available() {
            self.wrong("the taskbar switch or its space didn’t match the installed tools");
        }
    }

    fn quick(&self) {
        use desk_tools::sound::{App, Now, Output};
        self.wait(700);
        let (d, mic) = (self.ui.global::<Desk>(), self.ui.global::<crate::Mic>());
        let mic_settings = Rc::new(Cell::new(0));
        let calls = mic_settings.clone();
        mic.on_settings(move |x, y| {
            assert!(x > 0. && y > 0., "Mic settings needs an anchor");
            calls.set(calls.get() + 1);
        });
        let open_mic_settings = || {
            let before = mic_settings.get();
            self.press("Mic settings");
            if mic_settings.get() != before + 1 { self.wrong("Mic settings didn’t open"); }
        };
        let undos = Rc::new(Cell::new(0));
        let calls = undos.clone();
        d.on_undo(move || calls.set(calls.get() + 1));
        let undo = || {
            let before = undos.get();
            let control: SharedString = Key::Control.into();
            self.window.dispatch_event(WindowEvent::KeyPressed { text: control.clone() });
            self.key("z");
            self.window.dispatch_event(WindowEvent::KeyReleased { text: control });
            self.settle();
            if undos.get() != before + 1 { self.wrong("Ctrl+Z didn’t reach Undo"); }
        };
        let presses = Rc::new(Cell::new(0));
        let count = presses.clone();
        mic.on_press(move || count.set(count.get() + 1));
        let asked = Rc::new(RefCell::new(Vec::new()));
        let heard = asked.clone();
        let mixer = crate::tools::volume::connect(&self.ui, move |ask| heard.borrow_mut().push(ask));
        let output = |id: &str, name: &str| Output { id: id.into(), name: name.into(), level: Some((0.72, false)) };
        let mut now = Now {
            outputs: vec![output("one", "Speakers"), output("two", "Headphones")],
            output: Some("one".into()), volume: 0.72, can_move_all: true, can_move_app: true,
            ..Default::default()
        };
        let apps: Vec<_> = ["Music", "Firefox", "Discord", "Steam", "Windows sounds"].iter().enumerate().map(|(i, name)| App {
            key: name.to_string(), name: name.to_string(), program: None, volume: [0.60, 0.85, 0.70, 0.40, 0.30][i],
            muted: false, on: if i == 1 { "two" } else { "one" }.into(), own: None, stayed: false, playing: i < 2, heard: true,
        }).collect();
        let lines = vec![
            crate::MicLine { name: "Discord".into(), says: "Listening".into(), ..Default::default() },
            crate::MicLine { name: "Krita".into(), dot: 1, says: "Open, not listening".into(), ..Default::default() },
        ];
        d.set_has_wifi(true);
        d.set_wifi(true);
        d.set_wifi_joined(true);
        d.set_has_bluetooth(true);
        d.set_bluetooth(true);
        let flipped = Rc::new(RefCell::new(vec![]));
        let sent = flipped.clone();
        d.on_switch_radio(move |wifi, on| sent.borrow_mut().push((wifi, on)));
        d.on_check_radios(|| {});
        if d.get_panel_only() {
            // Capture every command locally, including Quit and the second Escape.
            let last = Rc::new(RefCell::new(None));
            let sent = last.clone();
            d.on_panel_done(move |value| *sent.borrow_mut() = Some(value.to_string()));
            let expect = |command: &str| {
                let got = last.borrow_mut().take();
                if got.as_deref() != Some(command) {
                    self.wrong(&format!("expected {command:?} from keyboard, got {got:?}"));
                }
            };
            for (width, height, scale) in [(1240, 640, 1.0), (1920, 1080, 1.0), (1920, 1080, 1.5), (2560, 1440, 2.0)] {
                *self.at.borrow_mut() = format!("{width}x{height}-{}", (scale * 100.0) as u32);
                let room = height as f32 / scale - 68.0;
                let fit = || {
                    crate::panel::measure(&self.ui, room);
                    self.settle();
                    let tall = self.ui.get_panel_tall();
                    if tall > room + 0.1 { self.wrong("the tray overflows the work area"); }
                    self.size([self.ui.get_panel_wide(), tall].map(|x| (x * scale).round() as u32).into(), scale);
                    self.point(1.0, 1.0);
                };
                #[cfg(feature = "jobs")]
                {
                    self.t3("none");
                    self.ui.global::<crate::Pc>().set_has_jobs(true);
                }
                d.set_mic(true);
                mic.set_expanded(false);
                mic.set_head("Discord is using the mic".into());
                mic.set_button("Mute all mics".into());
                mic.set_tone(1);
                mic.set_sub("Headset mic is on".into());
                mic.set_lines(crate::model(lines.clone()));
                now.apps = apps.clone();
                mixer.show(now.clone());
                self.settle();
                fit();
                self.keep("tray");
                self.check_bar();
                let size = self.ui.window().size();
                if !desk_control::PRIVATE_BUILD && self.controls().iter().any(|(_, name, _)| name.starts_with("Rocker’s taskbar") || name == "Lights on") {
                    self.wrong("private controls reached the public tray");
                }
                if d.get_dock_available() && BAR.lock().unwrap().2 == 0 {
                    self.switch_bar("tray-switching", true, false);
                    self.keep("tray-on");
                    self.switch_bar("tray-bringing-back", false, false);
                    self.switch_bar("tray-switching-again", false, true);
                    self.keep("tray-failed");
                    if self.ui.window().size() != size { self.wrong("the tray resized on a taskbar reply"); }
                    d.set_dock_error("".into());
                }
                self.press("Wi-Fi");
                self.press("Bluetooth");
                if flipped.take() != [(true, false), (false, false)] { self.wrong("the Wi-Fi and Bluetooth switches didn’t each ask once"); }
                d.set_wifi(false);
                d.set_bluetooth_error("Windows didn’t switch it".into());
                self.settle();
                self.keep("tray-wifi-off");
                d.set_wifi(true);
                d.set_bluetooth_error("".into());
                if self.has("Open the Rocker app").is_none() { self.wrong("missing Open the Rocker app"); }
                if self.has("Close Quick controls").is_none() { self.wrong("the panel has no X"); }
                self.press("More");
                self.settle();
                if !d.get_panel_more() || self.has("Settings").is_none() || !self.controls().iter().any(|(_, name, _)| name.starts_with("Turn Rocker off")) {
                    self.wrong("the three dots don’t show Settings and Turn Rocker off");
                }
                self.keep("tray-more");
                for (arrow, action) in [(Key::DownArrow, "quit"), (Key::DownArrow, "setup"),
                                        (Key::UpArrow, "quit"), (Key::UpArrow, "setup")] {
                    self.key(arrow);
                    self.key(Key::Return);
                    expect(action);
                }
                self.escape();
                if d.get_panel_more() || self.ui.window().size() != size || last.borrow().is_some() {
                    self.wrong("Escape didn’t close only the menu");
                }
                self.key(Key::Return);
                if !d.get_panel_more() { self.wrong("the three dots didn’t regain focus"); }
                self.escape();
                self.escape();
                expect("");
                // Beside More is the X. It closes only the panel, so it never says "quit".
                self.key(Key::DownArrow);
                self.key(Key::Return);
                expect("");
                // From the X, Down follows Tab to Mute and the output picker.
                // Only when the slider itself has focus may an arrow change it.
                use desk_tools::sound::Ask;
                asked.borrow_mut().clear();
                self.key(Key::DownArrow);
                self.key(Key::Return);
                if !matches!(asked.borrow().as_slice(), [Ask::Mute(None, true)]) {
                    self.wrong("Down from the X didn’t choose the speaker button");
                }
                asked.borrow_mut().clear();
                self.key(Key::DownArrow);
                self.key(Key::Tab);
                if !asked.borrow().is_empty() { self.wrong("moving to the slider changed the volume"); }
                self.key(Key::DownArrow);
                if !asked.borrow().iter().any(|a| matches!(a, Ask::OutputVolume(id, v) if id == "one" && *v < 0.72)) {
                    self.wrong("the speaker slider didn’t keep Down");
                }
                asked.borrow_mut().clear();
                self.key(Key::Tab);
                self.key(Key::UpArrow);
                if !asked.borrow().is_empty() { self.wrong("returning to the slider changed the volume"); }
                self.key(Key::UpArrow);
                if !asked.borrow().iter().any(|a| matches!(a, Ask::OutputVolume(id, _) if id == "one")) {
                    self.wrong("the speaker slider didn’t keep Up");
                }
                asked.borrow_mut().clear();
                mixer.show(now.clone());
                self.press("Close Quick controls");
                expect("");
                self.press("More");
                self.escape();
                // Traverse the lower action rows in both directions.
                let mut actions = Vec::new();
                if self.ui.global::<crate::Pc>().get_has_jobs() { actions.push("jobs"); }
                if d.get_apps_page() { actions.push("apps"); }
                actions.extend(["disk", "pc", "open"]);
                for action in &actions {
                    self.key(Key::UpArrow);
                    self.key(Key::Return);
                    expect(action);
                }
                for action in actions.iter().rev().skip(1) {
                    self.key(Key::DownArrow);
                    self.key(Key::Return);
                    expect(action);
                }
                self.key(Key::DownArrow);
                self.key(Key::Return);
                if !d.get_panel_more() { self.wrong("couldn’t leave the last panel row"); }
                self.escape();
                self.press_like("Discord is using the mic.");
                fit();
                if !mic.get_expanded() || presses.get() != 0 { self.wrong("opening mic details toggled mute or didn’t open"); }
                self.keep("tray-mic");
                open_mic_settings();
                undo();
                if !self.ui.global::<Volume>().get_folded() && room < 580.0 && desk_control::PRIVATE_BUILD {
                    self.wrong("the low tray didn’t make room for the mic");
                }
                mic.set_lines(crate::model(lines.iter().cycle().take(7).cloned().collect()));
                self.settle();
                self.press("Next mic apps");
                if mic.get_first() != 2 { self.wrong("the mic list didn’t advance"); }
                self.keep("tray-more-mics");
                self.escape();
                fit();
                if mic.get_expanded() || self.ui.window().size() != size { self.wrong("Escape didn’t restore the folded tray"); }
            }
            return;
        }
        for (w, h, scale) in self.sizes() {
            self.size((w,h), scale);
            self.press("Quick controls");
            d.set_mic(true);
            mic.set_head("Discord is using the mic".into());
            mic.set_button("Mute all mics".into());
            mic.set_tone(1);
            mic.set_sub("Headset mic is on".into());
            mic.set_lines(crate::model(lines.clone()));
            #[cfg(feature = "jobs")]
            self.t3("none");
            now.apps = apps.clone();
            mixer.show(now.clone());
            self.settle();
            self.press("Quick controls");
            if !d.get_quick() || !mic.get_expanded() { self.wrong("Quick controls didn’t stay open"); }
            self.point(1.0, 1.0);
            self.keep("quick");
            self.check_bar();
            self.press_like("Choose output, currently");
            if !self.ui.global::<Volume>().get_choosing() { self.wrong("the output button didn’t open its menu"); }
            self.picture_of("quick-outputs", false);
            self.escape();
            if self.ui.global::<Volume>().get_choosing() || !mic.get_expanded() { self.wrong("Escape closed the wrong layer"); }
            self.press("Mute Speakers");
            if !matches!(asked.borrow().as_slice(), [desk_tools::sound::Ask::Mute(None, true)]) {
                self.wrong("the master mute didn’t reach the mixer");
            }
            asked.borrow_mut().clear();
            let before = presses.get();
            open_mic_settings();
            if self.controls().iter().any(|(_, name, _)| name.ends_with("mic details")) || self.has("Mic settings").is_none() {
                self.wrong("mic details must stay open on the page without a fold button");
            }
            self.press("Mute all mics");
            if !mic.get_expanded() || presses.get() != before + 1 { self.wrong("only Mute should mute"); }
            self.press("Settings");
            if d.get_panel() != "setup" { self.wrong("Settings didn’t open over Quick controls"); }
            self.check_bar();
            self.keep("quick-settings");
            undo();
            self.escape();
            if !d.get_panel().is_empty() || !mic.get_expanded() { self.wrong("closing Settings also closed mic details"); }
            self.escape();
            if !mic.get_expanded() || !d.get_quick() { self.wrong("Escape hid the mic or left Quick controls"); }
            if d.get_dock_available() && BAR.lock().unwrap().2 == 0 {
                self.switch_bar("switching", true, false);
                self.keep("taskbar-on");
                self.press("Settings");
                self.switch_bar("bringing-back", false, false);
                self.escape();
                self.switch_bar("switching-again", false, true);
                self.keep("taskbar-failed");
                self.press("Settings");
                self.keep("settings-failed");
                self.escape();
            }
            if !desk_control::PRIVATE_BUILD && self.controls().iter().any(|(_, name, _)| name.starts_with("Rocker’s taskbar") || name == "Lights on") {
                self.wrong("private tools reached the public page");
            }
            now.apps = apps.iter().cycle().take(32).enumerate().map(|(i, a)| App { key: i.to_string(), ..a.clone() }).collect();
            mixer.show(now.clone());
            self.settle();
            self.keep("quick-many");
            self.press("Next");
            if self.ui.global::<Volume>().get_from() == 0 { self.wrong("couldn’t reach the next mixer page"); }
            #[cfg(feature = "jobs")]
            {
                self.t3("open");
                self.settle();
                self.press_like(self.ui.global::<crate::Waiting>().get_words().as_str());
                self.picture_of("quick-chats", false);
                self.escape();
                if self.ui.global::<crate::Waiting>().get_choosing() || !mic.get_expanded() { self.wrong("Escape didn’t close only the chat list"); }
            }
            if desk_control::PRIVATE_BUILD {
                self.press("Theme");
                undo();
            }
            self.press("Running now");
            d.set_dock_error("".into());
            if d.get_top() != 1 { self.wrong("couldn’t leave Quick controls"); }
        }
    }

    fn panel(&self) {
        self.wait(1500);
        // Every light reading shows his settings again, which would put the microphone's row back in the middle of a click.
        EDITOR.with(|e| e.borrow().as_ref().unwrap().live.finish());
        self.settle();
        let (volume, desk) = (self.ui.global::<Volume>(), self.ui.global::<Desk>());
        let (real, looks) = (volume.get_apps(), desk.get_looks());
        let row = |name: &str, volume: f32, picture: Option<Tool>| VolumeRow {
            key: name.into(),
            name: name.into(),
            volume,
            place: "Speakers".into(),
            can_move: true,
            has_icon: picture.is_some(),
            icon: picture.map(|tool| {
                let p = rocker_theme::icon(tool, &rocker_theme::now(), true, 44);
                Image::from_rgba8(SharedPixelBuffer::clone_from_slice(&p.rgba, p.size, p.size))
            }).unwrap_or_default(),
            ..Default::default()
        };
        // Keep icon coverage without looking for installed programs in a stand-in run.
        let muted = VolumeRow { muted: true, note: "Muted".into(), ..row("Browser", 0.4, Some(Tool::Search)) };
        let three = vec![row("Player", 0.6, Some(Tool::Volume)), row("Recorder", 0.85, Some(Tool::Mic)), muted];
        let many: Vec<VolumeRow> = (1..=30).map(|n| row(&format!("Player {n} with a name that goes on and on"), n as f32 / 30.0, None)).collect();
        for (w, h, scale) in [(1240, 640, 1.0), (1920, 1080, 1.0), (1920, 1080, 1.5), (2560, 1440, 1.0), (2560, 1440, 1.5), (2560, 1440, 2.0)] {
            *self.at.borrow_mut() = format!("{w}x{h}-{}", (scale * 100.0) as u32);
            // What panel.rs works out from the screen: the taskbar is 48 tall, with a gap of 10 above and below the panel.
            let room = h as f32 / scale - 48.0 - 20.0;
            const PUBLIC: [&str; 11] = ["now", "three", "many", "outputs", "no-looks", "blocked", "mic", "mic-muted", "mic-many", "wrong", "wrong-many"];
            #[allow(unused_mut)]
            let mut states = PUBLIC.to_vec();
            #[cfg(feature = "jobs")]
            states.extend(t3::STATES);
            for state in states {
                let t3 = !PUBLIC.contains(&state);
                let short = state == "open-short";
                // The panel he has, with one app, the microphone, the jobs, and the dock.
                let whole = t3 && !short || state == "mic-many" || state.starts_with("wrong");
                #[cfg(feature = "jobs")]
                {
                    self.t3(state);
                    desk.set_dock_available(whole);
                    desk.set_dock_known(true);
                    self.ui.global::<crate::Pc>().set_has_jobs(whole);
                }
                // The most a failed change can add, on top of everything else.
                volume.set_wrong(if state.starts_with("wrong") { "Windows didn’t change the volume" } else { "" }.into());

                volume.set_apps(match state {
                    "now" => real.clone(),
                    "many" | "mic-many" | "wrong-many" => ModelRc::new(VecModel::from(many.clone())),
                    _ if short => ModelRc::default(),
                    _ if t3 || state == "wrong" => ModelRc::new(VecModel::from(vec![row("Music", 0.6, None)])),
                    _ => ModelRc::new(VecModel::from(three.clone())),
                });
                desk.set_looks(if state == "no-looks" || short { ModelRc::default() } else { looks.clone() });
                // Made up. Nothing here reads a microphone.
                desk.set_mic(state.starts_with("mic") || whole);
                let mic = self.ui.global::<crate::Mic>();
                let (head, button, tone) = if state == "mic-muted" { ("Muted everywhere", "Unmute", 2) } else { ("2 apps are listening", "Mute all mics", 1) };
                (mic.set_head(head.into()), mic.set_button(button.into()), mic.set_tone(tone), mic.set_muted(state == "mic-muted"));
                desk.set_search_words("Ctrl+Alt+Space".into());
                desk.set_blocked(if state == "blocked" { "The settings can't be read" } else { "" }.into());
                self.settle();
                crate::panel::measure(&self.ui, room);
                self.settle();
                let tall = self.ui.get_panel_tall();
                if tall > room {
                    self.wrong(&format!("{state}: the panel is {tall:.0} tall, and there's room for {room:.0}"));
                }
                self.size([self.ui.get_panel_wide(), tall].map(|v| (v * scale).round() as u32).into(), scale);
                if !desk_control::PRIVATE_BUILD {
                    for label in ["Brightness", "Lights on", "Use the dock", "Use Windows’ taskbar", "Jobs"] {
                        if self.has(label).is_some() { self.wrong(&format!("unexpected public tray control: {label}")); }
                    }
                }
                if state == "outputs" {
                    // Opening the list changes nothing. Picking from it would, so nothing is picked.
                    self.press_like("Choose output, currently");
                }
                #[cfg(feature = "jobs")]
                self.t3_open(state, tall);
                self.point(1.0, 1.0);
                // A list that's open is meant to cover what's under it.
                self.picture_of(&format!("panel-{state}"), state != "outputs" && !state.starts_with("open"));
                volume.set_choosing(false);
                #[cfg(feature = "jobs")]
                self.t3_close();
            }
        }
    }
}

struct Seen {
    what: String,
    text: bool,
    control: bool,
    at: Spot,
    /// In a panel that's open over the page, like Setup.
    on_top: bool,
}

/// How something is told apart from the rest: what it is, and where.
fn mark(e: &ElementHandle) -> String {
    let (at, size) = (e.absolute_position(), e.size());
    format!("{:?} {:?} {:.1},{:.1} {:.1}x{:.1}", e.id(), e.accessible_label(), at.x, at.y, size.width, size.height)
}

fn spot(e: &ElementHandle) -> Spot {
    (e.absolute_position().x, e.absolute_position().y, e.size().width, e.size().height)
}

fn inside((x, y, w, h): Spot, (ox, oy, ow, oh): Spot) -> bool {
    x > ox - 0.6 && y > oy - 0.6 && x + w < ox + ow + 0.6 && y + h < oy + oh + 0.6
}

fn is_control(role: Option<AccessibleRole>) -> bool {
    use AccessibleRole::*;
    matches!(role, Some(Button | Slider | Switch | Tab | TextInput | ListItem | Checkbox))
}

fn over((ax, ay, aw, ah): Spot, (bx, by, bw, bh): Spot) -> bool {
    // A pixel of touching is only rounding.
    (ax + aw).min(bx + bw) - ax.max(bx) > 1.0 && (ay + ah).min(by + bh) - ay.max(by) > 1.0
}

/// Something cut off or drawn over something else, or a control with no name. After tools/try/src/audit.rs.
fn problems(ui: &DeskWindow, wide: f32, tall: f32) -> Vec<String> {
    let (mut wrong, mut seen): (Vec<String>, Vec<Seen>) = (vec![], vec![]);
    // What's in a panel covers the page on purpose, but it has to stay inside the panel.
    let mut on_top = HashMap::new();
    let menus = ui.root_element().query_descendants().match_type_name("MoreMenu").find_all();
    for panel in ui.root_element().query_descendants().match_inherits("Panel").find_all().into_iter().chain(menus) {
        panel.query_descendants().match_predicate(|_| true).find_all().iter().for_each(|e| _ = on_top.insert(mark(e), spot(&panel)));
    }
    // The drawing of the desk fills its page and is cut off at the page's edge, clicks and all.
    let mut drawn = HashMap::new();
    for page in ui.root_element().query_descendants().match_type_name("DeskPage").find_all() {
        page.query_descendants().match_predicate(|_| true).find_all().iter().for_each(|e| _ = drawn.insert(mark(e), spot(&page)));
    }
    // Drag the lower part small and what's on the right scrolls, so only what shows of it counts.
    let mut scrolls = HashMap::new();
    if ui.global::<crate::Pc>().get_share() < 0.4 {
        for right in ui.root_element().query_descendants().match_type_name("Chosen").find_all() {
            right.query_descendants().match_predicate(|_| true).find_all().iter().for_each(|e| _ = scrolls.insert(mark(e), spot(&right)));
        }
    }
    for e in ui.root_element().query_descendants().match_predicate(|_| true).find_all() {
        let mut at = spot(&e);
        let key = mark(&e);
        if let Some(&(_, top, _, high)) = scrolls.get(&key) {
            let y = at.1.max(top);
            at = (at.0, y, at.2, (at.1 + at.3).min(top + high) - y);
        }
        let (page, panel) = (drawn.get(&key), on_top.get(&key));
        if let (Some(&(px, py, pw, ph)), true) = (page, is_control(e.accessible_role())) {
            let (x, y) = (at.0.max(px), at.1.max(py));
            at = (x, y, (at.0 + at.2).min(px + pw) - x, (at.1 + at.3).min(py + ph) - y);
        }
        let (x, y, w, h) = at;
        if w <= 0.0 || h <= 0.0 || e.computed_opacity() == 0.0 {
            continue;
        }
        let text = e.type_name().is_some_and(|t| t == "Text") || e.bases().is_some_and(|mut b| b.any(|b| b == "Text"));
        let control = is_control(e.accessible_role());
        let label = e.accessible_label().unwrap_or_default();
        let what = format!("{} \"{label}\"", e.id().or(e.type_name()).unwrap_or_default());
        // Words that aren't there can't be in the way, and a tip is meant to be on top.
        if !text && !control || text && !control && (label.is_empty() || what.starts_with("DeskWindow::words")) {
            continue;
        }
        if control && label.trim().is_empty() {
            wrong.push(format!("no name for a screen reader: {what} at {x:.0},{y:.0}"));
        }
        if x < -0.6 || y < -0.6 || x + w > wide + 0.6 || y + h > tall + 0.6 {
            wrong.push(format!("outside the window: {what} at {x:.0},{y:.0} {w:.0}x{h:.0}"));
        }
        if let Some(&panel) = panel.or(page).filter(|p| !inside(at, **p)) {
            wrong.push(format!("runs out of what it's in: {what} at {x:.0},{y:.0} {w:.0}x{h:.0}, which is {panel:?}"));
        }
        seen.push(Seen { what, text, control, at, on_top: panel.is_some() });
    }
    // The cross inside a search box belongs there.
    let holds = |a: &Seen, b: &Seen| (a.what.starts_with("Find::") || a.what.starts_with("PcStrip::looking")) && b.what.contains("\"Clear\"");
    // In the drawing of the desk, the keyboard and the mouse are on the mousemat.
    let mat = |a: &Seen| a.what.contains(", mousemat");
    for (i, a) in seen.iter().enumerate() {
        for b in &seen[i + 1..] {
            if ((a.text && b.text) || (a.control && b.control)) && a.on_top == b.on_top && over(a.at, b.at) && !holds(a, b) && !mat(a) {
                wrong.push(format!("over each other: {} at {:.0},{:.0} and {} at {:.0},{:.0}", a.what, a.at.0, a.at.1, b.what, b.at.0, b.at.1));
            }
        }
    }
    wrong
}
