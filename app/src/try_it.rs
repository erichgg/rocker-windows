//! Goes through the whole app without a window: the real pages, with the real code behind them, drawn into memory. Only in
//! a build with `--features try`, never in the one he runs. tests/see_app.sh starts it, on stand-in lights.
//!
//!     desk-control --try window FOLDER    every page, menu, and state, at every size and scaling
//!     desk-control --try panel FOLDER     the panel over the tray icon, the same way
//!     desk-control --try odd FOLDER       the pages in an odd order, quickly, with things left open
//!     desk-control --try names FOLDER     what every control on each page is called
//!     desk-control --try theme FOLDER     the Theme page alone: every theme, colour, and text size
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
            for label in ["Lights and mouse", "Theme", "Jobs", "Colour match", "Open Running now with Ctrl+Shift+Esc"] {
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

    /// The way it's installed: no Apps tab, and Startup opens Windows' own page.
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
            if self.ui.global::<Desk>().get_top() != 1 {
                self.wrong("Startup left Running now");
            }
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
        const SWITCH: &str = "Microphone icon by the clock";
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
                    desk.set_search_words("Ctrl Alt Space".into());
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

    fn disk(&self) {
        self.tab(2);
        self.until("the list of folders", 10, |t| t.controls().iter().any(|c| c.0 == AccessibleRole::ListItem));
        self.keep("disk");
        self.press_like("Shrank");
        self.wait(80);
        self.keep("disk-shrank");
        self.press_like("Grew");
        self.key(Key::DownArrow);
        self.wait(80);
        self.keep("disk-second");
        self.find("disk", "Find a folder", "temp");
    }

    fn apps(&self) {
        self.tab(3);
        self.until("the list of apps", 10, |t| t.controls().iter().any(|c| c.0 == AccessibleRole::ListItem));
        self.wait(400);
        self.keep("apps");
        for tab in ["Not opened", "Windows can't say", "Starts with Windows", "All"] {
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
                let (head, button, tone) = if state == "mic-muted" { ("Muted everywhere", "Unmute", 2) } else { ("2 apps are listening", "Mute everywhere", 1) };
                (mic.set_head(head.into()), mic.set_button(button.into()), mic.set_tone(tone), mic.set_muted(state == "mic-muted"));
                desk.set_search_words("Ctrl Alt Space".into());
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
                    self.press_like("Where Everything plays");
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
    for panel in ui.root_element().query_descendants().match_inherits("Panel").find_all() {
        panel.query_descendants().match_predicate(|_| true).find_all().iter().for_each(|e| _ = on_top.insert(mark(e), spot(&panel)));
    }
    // The drawing of the desk fills its page and is cut off at the page's edge, clicks and all.
    let mut drawn = HashMap::new();
    for page in ui.root_element().query_descendants().match_type_name("DeskPage").find_all() {
        page.query_descendants().match_predicate(|_| true).find_all().iter().for_each(|e| _ = drawn.insert(mark(e), spot(&page)));
    }
    for e in ui.root_element().query_descendants().match_predicate(|_| true).find_all() {
        let mut at = spot(&e);
        let key = mark(&e);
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
