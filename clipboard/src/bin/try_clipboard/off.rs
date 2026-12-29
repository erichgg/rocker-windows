//! The real window, drawn into memory. Nothing reaches the screen.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use desk_clipboard::Core;
use desk_clipboard::window::{self, TALL, Ui, WIDE};
use desk_search::stage::{Screen, Shape};
use slint::ComponentHandle;
use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType};
use slint::platform::{Key, Platform, WindowAdapter, WindowEvent, set_platform};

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
}

/// Once, before anything else here.
pub fn begin() {
    set_platform(Box::new(Off(Instant::now()))).expect("only one platform");
}

pub fn screen(size: [i32; 2], scale: f32) -> Screen {
    Screen { at: [0, 0], size, work_bottom: size[1] - (48.0 * scale) as i32, scale }
}

pub struct Shown {
    shape: Shape,
    screen: Screen,
    window: Rc<MinimalSoftwareWindow>,
}

/// Open it as if the shortcut had been pressed on this screen.
pub fn open(core: &Arc<Core>, screen: Screen) -> Shown {
    SCALE.set(screen.scale);
    let shape = Shape::new(screen, WIDE, TALL);
    let mut ui = Ui::new(core.clone(), shape, || {}).expect("the window");
    ui.update();
    ui.win.show().expect("shown");
    let window = LAST.with(|l| l.borrow_mut().take()).expect("the window's own");
    window.dispatch_event(WindowEvent::WindowActiveChanged(true));
    ui.win.invoke_start();
    window::put(ui);
    Shown { shape, screen, window }
}

impl Shown {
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

    /// Press at a place in the window, let `during` happen while the button is down, and let go there.
    #[cfg(test)]
    pub fn hold(&self, x: f32, y: f32, during: impl FnOnce()) {
        use slint::platform::PointerEventButton::Left;
        let position = slint::LogicalPosition::new(x, y);
        self.draw();
        self.window.dispatch_event(WindowEvent::PointerMoved { position });
        self.window.dispatch_event(WindowEvent::PointerPressed { position, button: Left });
        during();
        self.draw();
        self.window.dispatch_event(WindowEvent::PointerReleased { position, button: Left });
        slint::platform::update_timers_and_animations();
    }

    /// Press at a place before the window has drawn its news, and let go after.
    #[cfg(test)]
    pub fn press_before_drawing(&self, x: f32, y: f32) {
        use slint::platform::PointerEventButton::Left;
        let position = slint::LogicalPosition::new(x, y);
        self.window.dispatch_event(WindowEvent::PointerMoved { position });
        self.window.dispatch_event(WindowEvent::PointerPressed { position, button: Left });
        self.draw();
        self.window.dispatch_event(WindowEvent::PointerReleased { position, button: Left });
        slint::platform::update_timers_and_animations();
    }

    /// Roll the wheel one step down over a place.
    #[cfg(test)]
    pub fn wheel(&self, x: f32, y: f32) {
        let position = slint::LogicalPosition::new(x, y);
        self.window.dispatch_event(WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: -60.0 });
        slint::platform::update_timers_and_animations();
    }

    /// Press a key, and only let Windows begin to repeat it after `wait`.
    #[cfg(test)]
    pub fn hold_key_late(&self, key: impl Into<slint::SharedString>, wait: Duration) {
        let text = key.into();
        self.window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        std::thread::sleep(wait);
        slint::platform::update_timers_and_animations();
        for _ in 0..3 { self.window.dispatch_event(WindowEvent::KeyPressRepeated { text: text.clone() }); }
        self.window.dispatch_event(WindowEvent::KeyReleased { text });
        slint::platform::update_timers_and_animations();
    }

    /// The other button, pressed and let go in the middle of a press.
    #[cfg(test)]
    pub fn right_click(&self, x: f32, y: f32) {
        use slint::platform::PointerEventButton::Right;
        let position = slint::LogicalPosition::new(x, y);
        self.window.dispatch_event(WindowEvent::PointerPressed { position, button: Right });
        self.window.dispatch_event(WindowEvent::PointerReleased { position, button: Right });
    }

    /// Hold a key down until Windows has repeated it three times.
    #[cfg(test)]
    pub fn hold_key(&self, key: impl Into<slint::SharedString>) {
        let text = key.into();
        self.window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        for _ in 0..3 { self.window.dispatch_event(WindowEvent::KeyPressRepeated { text: text.clone() }); }
        self.window.dispatch_event(WindowEvent::KeyReleased { text });
        slint::platform::update_timers_and_animations();
    }

    #[cfg(test)]
    pub fn shift_enter(&self) {
        self.window.dispatch_event(WindowEvent::KeyPressed { text: Key::Shift.into() });
        self.key(Key::Return);
        self.window.dispatch_event(WindowEvent::KeyReleased { text: Key::Shift.into() });
    }

    pub fn typing(&self, text: &str) {
        text.chars().for_each(|c| self.key(c));
    }

    /// The way he'd get there without a mouse. He has seen the page first, because its buttons only act on what was drawn.
    pub fn settings(&self) {
        self.draw();
        self.key(Key::Tab);
        self.key(Key::Return);
    }

    fn size(&self) -> [usize; 2] {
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
            window::drawn(); // as stage::listen does for the real one
            self.window.request_redraw();
            self.window.draw_if_needed(|r| drop(r.render(&mut px, w)));
        }
        px
    }

    /// Where it would be on the whole screen.
    pub fn on_screen(&self) -> (usize, usize, Vec<u8>) {
        let (px, [w, h], [sw, sh]) = (self.draw(), self.size(), self.screen.size.map(|v| v as usize));
        let ([x0, y0], scale) = (self.shape.place().map(|v| v as usize), self.screen.scale);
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
