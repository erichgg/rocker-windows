//! Where the small windows live: one thread, asleep unless one of them is open, and how big they are and where.
//!
//! The window toolkit only allows one such thread in a program, so every small window in the tray shares this one.

use std::cell::Cell;
use std::sync::mpsc::channel;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use slint::ComponentHandle;
use slint::winit_030::winit::dpi::{PhysicalPosition, PhysicalSize};
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::winit::event_loop::EventLoop;
use slint::winit_030::winit::platform::windows::{Color, CornerPreference, EventLoopBuilderExtWindows, WindowAttributesExtWindows, WindowExtWindows};
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::winit::window::Theme;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromWindow};
use windows::Win32::System::Memory::{HEAP_INFORMATION_CLASS, HeapSetInformation};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Leave time to see a new action before a second press can take it.
pub const SECOND_PRESS: Duration = Duration::from_millis(700);

/// Started or not, and why not.
static STAGE: OnceLock<Mutex<Option<Result<(), String>>>> = OnceLock::new();

thread_local! {
    static MIC_WARNING: Cell<bool> = const { Cell::new(false) };
    /// Where the next window goes. It's made there, so it never jumps, and it's the right size for that screen.
    static NEXT: Cell<Option<([i32; 2], [u32; 2], bool)>> = const { Cell::new(None) };
}

/// Do this on the windows' thread, which starts the first time it's needed.
pub fn run(job: impl FnOnce() + Send + 'static) -> Result<(), String> {
    start()?;
    slint::invoke_from_event_loop(job).map_err(|e| e.to_string())
}

/// Start the thread, and wait until it can take work.
pub fn start() -> Result<(), String> {
    let mut stage = STAGE.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(result) = &*stage {
        return result.clone();
    }
    let (say, hear) = channel();
    let thread = std::thread::Builder::new().name("small-windows".into()).spawn(move || {
        let ready = select();
        let ok = ready.is_ok();
        let _ = say.send(ready);
        if ok {
            // Stays when the last window closes, asleep until the next one.
            let _ = slint::run_event_loop_until_quit();
        }
    });
    let result = match thread {
        Ok(_) => hear.recv_timeout(Duration::from_secs(10)).unwrap_or_else(|_| Err("the windows' thread didn't start".into())),
        Err(e) => Err(e.to_string()),
    };
    *stage = Some(result.clone());
    result
}

/// The theme has changed, so colour every small window that's made. If none ever was, there's nothing to do, and this doesn't
/// start the thread.
pub fn repaint() {
    let up = STAGE.get().is_some_and(|s| matches!(&*s.lock().unwrap_or_else(|e| e.into_inner()), Some(Ok(()))));
    if up {
        let _ = slint::invoke_from_event_loop(|| { rocker_theme::repaint(); crate::window::repaint(); });
    }
}

/// Let the line Windows draws round a small window follow the theme too.
pub fn follow_theme<T: ComponentHandle + 'static>(win: &T) {
    let win = win.as_weak();
    rocker_theme::follow(Box::new(move |look| {
        let Some(win) = win.upgrade() else { return false };
        let p = look.colours;
        win.window().with_winit_window(|w| {
            w.set_theme(Some(if p.dark { Theme::Dark } else { Theme::Light }));
            w.set_border_color(Some(Color::from_rgb(p.line.0, p.line.1, p.line.2)));
        });
        true
    }));
}

fn select() -> Result<(), String> {
    // The toolkit expects the program's first thread, and that one belongs to the tray icon.
    let mut events = EventLoop::with_user_event();
    events.with_any_thread(true);
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .with_winit_event_loop_builder(events)
        .with_winit_window_attributes_hook(move |window| {
            let p = rocker_theme::now().colours;
            let window = window
                .with_theme(Some(if p.dark { Theme::Dark } else { Theme::Light }))
                .with_skip_taskbar(true)
                .with_undecorated_shadow(true)
                .with_corner_preference(CornerPreference::Round)
                .with_border_color(Some(Color::from_rgb(p.line.0, p.line.1, p.line.2)));
            let window = if MIC_WARNING.take() { window.with_class_name("Rocker.MicrophoneWarning") } else { window };
            match NEXT.take() {
                Some(([x, y], [w, h], keyboard)) => window.with_position(PhysicalPosition::new(x, y)).with_inner_size(PhysicalSize::new(w, h)).with_active(keyboard),
                None => window,
            }
        })
        .select()
        .map_err(|e| e.to_string())
}

/// Say where the next window goes, just before making it.
pub fn place_next(at: [i32; 2], size: [u32; 2]) {
    NEXT.set(Some((at, size, true)));
}

/// The same, for one that leaves the keyboard where it is.
pub fn place_next_quietly(at: [i32; 2], size: [u32; 2]) {
    NEXT.set(Some((at, size, false)));
}

/// Consume the class on this creation only, including a failed creation.
pub fn microphone_warning<T>(make: impl FnOnce() -> T) -> T {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) { MIC_WARNING.set(false); }
    }
    let _reset = Reset;
    MIC_WARNING.set(true);
    make()
}

/// Never give this window the keyboard, not even when it's clicked. Call it once it's shown.
pub fn never_in_front<T: ComponentHandle + 'static>(win: &T) {
    let win = win.clone_strong();
    let _ = slint::spawn_local(async move {
        if win.window().winit_window().await.is_ok()
            && let Some(n) = number(win.window())
        {
            let w = HWND(n as *mut _);
            unsafe { SetWindowLongPtrW(w, GWL_EXSTYLE, GetWindowLongPtrW(w, GWL_EXSTYLE) | WS_EX_NOACTIVATE.0 as isize) };
        }
    });
}

/// Windows' number for a window, once the toolkit has made it.
fn number(window: &slint::Window) -> Option<isize> {
    match window.with_winit_window(|w| w.window_handle().map(|h| h.as_raw())) {
        Some(Ok(RawWindowHandle::Win32(w))) => Some(w.hwnd.get()),
        _ => None,
    }
}

/// The window that really has the keyboard.
fn in_front() -> isize {
    unsafe { GetForegroundWindow() }.0 as isize
}

/// `lost` is called when the keyboard goes to another window, and `drawn` just before each time it's drawn.
pub fn listen(window: &slint::Window, lost: impl Fn() + Clone + 'static, drawn: fn()) {
    let had = Cell::new(false);
    window.on_winit_window_event(move |window, event| {
        match event {
            WindowEvent::KeyboardInput { .. } | WindowEvent::MouseInput { .. } => had.set(true),
            // When Windows won't give it the keyboard it flashes it instead, and the toolkit takes each flash for
            // getting the keyboard and losing it again.
            WindowEvent::Focused(true) if number(window) == Some(in_front()) => had.set(true),
            WindowEvent::Focused(false) if had.get() => {
                let (us, lost) = (number(window), lost.clone());
                // Not from inside the event, because the window may be dropped by it.
                slint::Timer::single_shot(Duration::ZERO, move || {
                    if us != Some(in_front()) {
                        lost();
                    }
                });
            }
            WindowEvent::RedrawRequested => drawn(),
            _ => {}
        }
        EventResult::Propagate
    });
}

/// Give our own window the keyboard, once the toolkit has really made it, which is a moment after `show`. Windows allows
/// this right after a shortcut. `refused` is called if it doesn't, or if the window never came.
pub fn keyboard_to<T: ComponentHandle + 'static>(win: &T, refused: impl FnOnce(&str) + 'static) {
    let win = win.clone_strong();
    let wait = async move {
        let made = win.window().winit_window().await;
        let handle = made.as_ref().ok().and_then(|w| w.window_handle().ok()).map(|h| h.as_raw());
        let Some(RawWindowHandle::Win32(w)) = handle else { return refused("the window was never made") };
        // Decision: not the toolkit's own way, which presses Alt for him to get past Windows' rules.
        if !unsafe { SetForegroundWindow(HWND(w.hwnd.get() as *mut _)) }.as_bool() {
            refused("Windows said no");
        }
    };
    let _ = slint::spawn_local(wait);
}

/// Give memory that's been freed back to Windows. Call it once a window is closed and dropped.
pub fn give_back() {
    // HEAP_OPTIMIZE_RESOURCES_INFORMATION: version 1, no flags.
    let all: [u32; 2] = [1, 0];
    let _ = unsafe { HeapSetInformation(None, HEAP_INFORMATION_CLASS(3), Some(all.as_ptr() as *const _), size_of_val(&all)) };
}

/// A screen, in its own pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub at: [i32; 2],
    pub size: [i32; 2],
    /// Where the part without the taskbar ends.
    pub work_bottom: i32,
    pub scale: f32,
}

impl Screen {
    /// The one the pointer is on.
    pub fn here() -> Screen {
        let mut p = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
            Screen::about(MonitorFromPoint(p, MONITOR_DEFAULTTOPRIMARY))
        }
    }

    /// The one a window is on.
    pub fn of(window: HWND) -> Screen {
        Screen::about(unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTOPRIMARY) })
    }

    fn about(monitor: HMONITOR) -> Screen {
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let (mut dpi, mut same) = (96, 96);
        unsafe {
            let _ = GetMonitorInfoW(monitor, &mut info);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
        }
        let r = info.rcMonitor;
        Screen { at: [r.left, r.top], size: [r.right - r.left, r.bottom - r.top], work_bottom: info.rcWork.bottom, scale: dpi as f32 / 96.0 }
    }
}

/// How the mockup is measured out, on one screen. Everything is in the toolkit's own pixels, before scaling.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    /// The text size. Every other size is a multiple of it.
    pub rem: f32,
    pub wide: f32,
    pub top: f32,
    /// The tallest it gets.
    pub most: f32,
    /// The tallest it can be and still be clear of the taskbar.
    pub room: f32,
    screen: Screen,
}

pub const HEADER: f32 = 3.9;
pub const LINE: f32 = 2.6;

impl Shape {
    /// `wide` and `tall` are the most it takes, in text sizes.
    pub fn new(screen: Screen, wide: f32, tall: f32) -> Shape {
        let [w, h] = screen.size.map(|v| v as f32 / screen.scale);
        // Bigger when he's asked for bigger words, and the window grows with them as far as the screen lets it.
        let rem = (14.0 + (h - 640.0).max(0.0) * 0.005) * rocker_theme::now().text;
        let top = (h * 0.09).max(28.0);
        let room = (screen.work_bottom - screen.at[1]) as f32 / screen.scale - top - 8.0;
        // The mockup leaves 128 at the bottom. On a very low screen that's most of it.
        let most = if h >= 500.0 { (h - 128.0).min(room) } else { room };
        Shape { rem, wide: (wide * rem).min(w - 80.0).floor(), top, most: most.min(tall * rem), room, screen }
    }

    /// How many lines there's room for, with a line under them for how many more there are.
    pub fn fits(&self, taken: f32) -> usize {
        let most = self.most.min(self.room - taken);
        (((most - (HEADER + 3.2) * self.rem) / (LINE * self.rem)).floor() as usize).max(1)
    }

    /// Where it goes, in the screen's own pixels.
    pub fn place(&self) -> [i32; 2] {
        let s = &self.screen;
        let left = (s.size[0] as f32 - self.wide * s.scale) / 2.0;
        [s.at[0] + left.round() as i32, s.at[1] + (self.top * s.scale).round() as i32]
    }

    /// The same, but in the middle of what's above the taskbar, for a window this tall.
    pub fn middle(&self, tall: f32) -> [i32; 2] {
        let s = &self.screen;
        let above = (s.work_bottom - s.at[1]) as f32 - tall * s.scale;
        [self.place()[0], s.at[1] + (above / 2.0).max(0.0).round() as i32]
    }

    pub fn pixels(&self, tall: f32) -> [u32; 2] {
        [self.wide, tall].map(|v| (v * self.screen.scale).round() as u32)
    }

    pub fn scale(&self) -> f32 {
        self.screen.scale
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(w: i32, h: i32, scale: f32) -> Shape {
        Shape::new(Screen { at: [0, 0], size: [w, h], work_bottom: h - (48.0 * scale) as i32, scale }, 66.0, 36.0)
    }

    #[test]
    fn as_drawn_and_always_on_the_screen() {
        // The mockup's own numbers.
        let s = shape(1240, 640, 1.0);
        assert_eq!((s.rem, s.wide, s.fits(0.0)), (14.0, 924.0, 11));
        assert_eq!(s.place(), [158, 58]);
        assert_eq!(shape(2560, 1440, 1.0).rem, 18.0);
        for (w, h) in [(1240, 640), (1920, 1080), (2560, 1440)] {
            for scale in [1.0, 1.25, 1.5, 2.0] {
                let s = shape(w, h, scale);
                let ([x, y], [wide, tall]) = (s.place(), s.pixels(s.most));
                assert!(x > 0 && x + wide as i32 <= w && y > 0 && y + tall as i32 <= h - (48.0 * scale) as i32, "{w}x{h} at {scale}: {s:?}");
                assert!(s.fits(0.0) >= 2, "{w}x{h} at {scale} has room for {}", s.fits(0.0));
            }
        }
        // A second screen to the left.
        let left = Screen { at: [-1920, 200], size: [1920, 1080], work_bottom: 1232, scale: 1.0 };
        assert!(Shape::new(left, 66.0, 36.0).place()[0] < 0);
    }
}
