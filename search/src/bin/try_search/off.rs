//! The real window, drawn into memory. Nothing reaches the screen.

#![allow(dead_code)] // each program that uses this uses a different part

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use desk_search::Search;
use desk_search::stage::{Screen, Shape};
use desk_search::window::{self, Ui};
use slint::ComponentHandle;
use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType};
use slint::platform::{EventLoopProxy, Key, Platform, WindowAdapter, WindowEvent, set_platform};

struct Off(Instant);

thread_local! {
    static SCALE: Cell<f32> = const { Cell::new(1.0) };
    static LAST: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
}

impl Platform for Off {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        let w = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        w.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: SCALE.get() });
        LAST.with(|l| *l.borrow_mut() = Some(w.clone()));
        Ok(w)
    }

    fn duration_since_start(&self) -> Duration {
        self.0.elapsed()
    }

    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Posted))
    }
}

type Job = Box<dyn FnOnce() + Send>;
static POSTED: Mutex<Vec<Job>> = Mutex::new(Vec::new());

/// What other threads ask of the window's, kept until [`pump`].
struct Posted;

impl EventLoopProxy for Posted {
    fn quit_event_loop(&self) -> Result<(), slint::EventLoopError> { Ok(()) }

    fn invoke_from_event_loop(&self, job: Job) -> Result<(), slint::EventLoopError> {
        POSTED.lock().unwrap().push(job);
        Ok(())
    }
}

/// One short turn of the window's thread.
pub fn pump() {
    std::thread::sleep(Duration::from_millis(5));
    let jobs = std::mem::take(&mut *POSTED.lock().unwrap());
    jobs.into_iter().for_each(|job| job());
    slint::platform::update_timers_and_animations();
}

/// Once, before anything else here.
pub fn begin() {
    set_platform(Box::new(Off(Instant::now()))).expect("only one platform");
}

pub fn screen(size: [i32; 2], scale: f32) -> Screen {
    Screen { at: [0, 0], size, work_bottom: size[1] - (48.0 * scale) as i32, scale }
}

pub struct Shown {
    pub shape: Shape,
    pub screen: Screen,
    /// The middle of the screen, where the Space preview goes.
    middle: bool,
    window: Rc<MinimalSoftwareWindow>,
}

/// Open it as if the shortcut had been pressed on this screen.
pub fn open(search: &Search, screen: Screen) -> Shown {
    SCALE.set(screen.scale);
    let core = search.core().clone();
    let shape = Shape::new(screen, 66.0, 36.0);
    let results = core.find("");
    let mut ui = Ui::new(core, shape, results, || {}).expect("the window");
    ui.update();
    ui.win.show().expect("shown");
    let window = LAST.with(|l| l.borrow_mut().take()).expect("the window's own");
    window.dispatch_event(WindowEvent::WindowActiveChanged(true));
    ui.win.invoke_start();
    window::put(ui);
    Shown { shape, screen, middle: false, window }
}

/// The Space preview of this file, as if Explorer were on this screen.
pub fn peek(file: &std::path::Path, screen: Screen) -> (Shown, desk_search::window::PeekWindow) {
    SCALE.set(screen.scale);
    let shape = Shape::new(screen, 44.0, 36.0);
    let win = desk_search::peek::make(shape, || {}).expect("the window");
    win.show().expect("shown");
    let window = LAST.with(|l| l.borrow_mut().take()).expect("the window's own");
    let [w, h] = shape.pixels(shape.most);
    window.set_size(slint::PhysicalSize::new(w, h));
    desk_search::peek::show_in(&win, file, [w, h - (2.4 * shape.rem * screen.scale) as u32]);
    (Shown { shape, screen, middle: true, window }, win)
}

impl Shown {
    pub fn is_open(&self) -> bool {
        let mut open = false;
        window::with(|ui| open = !ui.finished);
        open
    }

    pub fn ui<T>(&self, job: impl FnOnce(&mut Ui) -> T) -> T {
        let mut out = None;
        window::with(|ui| out = Some(job(ui)));
        slint::platform::update_timers_and_animations();
        out.expect("it's open")
    }

    /// Press and let go, through the same way in as a real key.
    pub fn key(&self, key: impl Into<slint::SharedString>) {
        let text = key.into();
        self.window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        self.window.dispatch_event(WindowEvent::KeyReleased { text });
        slint::platform::update_timers_and_animations();
    }

    #[cfg(test)]
    pub fn hold_enter(&self) {
        self.window.dispatch_event(WindowEvent::KeyPressed { text: Key::Return.into() });
        self.window.dispatch_event(WindowEvent::KeyPressRepeated { text: Key::Return.into() });
        self.window.dispatch_event(WindowEvent::KeyReleased { text: Key::Return.into() });
        slint::platform::update_timers_and_animations();
    }

    pub fn admin(&self) {
        self.window.dispatch_event(WindowEvent::KeyPressed { text: Key::Shift.into() });
        self.ctrl(Key::Return);
        self.window.dispatch_event(WindowEvent::KeyReleased { text: Key::Shift.into() });
    }

    pub fn ctrl(&self, key: impl Into<slint::SharedString>) {
        self.window.dispatch_event(WindowEvent::KeyPressed { text: Key::Control.into() });
        self.key(key);
        self.window.dispatch_event(WindowEvent::KeyReleased { text: Key::Control.into() });
    }

    /// Put the pointer on the name under the preview: the first place down the middle of the preview where it says it's cut.
    pub fn point_at_name(&self) {
        self.draw();
        let (size, scale) = (self.size(), self.screen.scale);
        let (x, h) = (size[0] as f32 / scale * 0.8, size[1] as f32 / scale);
        for y in (0..h as i32).step_by(6) {
            self.window.dispatch_event(WindowEvent::PointerMoved { position: slint::LogicalPosition::new(x, y as f32) });
            slint::platform::update_timers_and_animations();
            if self.ui(|ui| !ui.win.get_whole().is_empty()) {
                return;
            }
        }
    }

    pub fn typing(&self, text: &str) {
        text.chars().for_each(|c| self.key(c));
    }

    pub fn size(&self) -> [usize; 2] {
        let s = self.window.size();
        [s.width as usize, s.height as usize]
    }

    /// The window by itself.
    pub fn draw(&self) -> Vec<PremultipliedRgbaColor> {
        let [w, h] = self.size();
        let mut px = vec![PremultipliedRgbaColor::default(); w * h];
        // Text is measured while drawing, and what depends on it is only right the time after.
        for _ in 0..3 {
            slint::platform::update_timers_and_animations();
            self.window.request_redraw();
            self.window.draw_if_needed(|r| drop(r.render(&mut px, w)));
        }
        window::with(|ui| ui.drawn(Some(Instant::now())));
        px
    }

    /// Where it would be on the whole screen.
    pub fn on_screen(&self) -> (usize, usize, Vec<u8>) {
        let (px, [w, h], [sw, sh]) = (self.draw(), self.size(), self.screen.size.map(|v| v as usize));
        let ([x0, y0], scale) = ((if self.middle { self.shape.middle(self.shape.most) } else { self.shape.place() }).map(|v| v as usize), self.screen.scale);
        let mut out: Vec<u8> = (0..sw * sh).flat_map(|i| if (i / sw) as i32 >= self.screen.work_bottom { [0x1C, 0x20, 0x22] } else { [0x2C, 0x3A, 0x45] }).collect();
        let round = 8.0 * scale;
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let far = |v: f32, size: f32| (round - v).max(v - (size - round)).max(0.0);
                let inside = round - far(fx, w as f32).hypot(far(fy, h as f32));
                if inside < 0.0 || y0 + y >= sh || x0 + x >= sw {
                    continue;
                }
                // Windows draws the line around it.
                let edge = inside.min(fx).min(fy).min(w as f32 - fx).min(h as f32 - fy) < 1.0;
                let p = px[y * w + x];
                let to = ((y0 + y) * sw + x0 + x) * 3;
                out[to..to + 3].copy_from_slice(&if edge { [0x3E, 0x41, 0x4A] } else { [p.red, p.green, p.blue] });
            }
        }
        (sw, sh, out)
    }
}

pub fn save(to: &std::path::Path, (w, h, px): (usize, usize, Vec<u8>)) {
    let mut e = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(to).unwrap()), w as u32, h as u32);
    e.set_color(png::ColorType::Rgb);
    e.set_compression(png::Compression::Fast);
    e.write_header().unwrap().write_image_data(&px).unwrap();
}
