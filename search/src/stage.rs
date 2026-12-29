//! Where the small windows live: one thread, asleep unless one of them is open, and how big they are and where.
//!
//! The window toolkit only allows one such thread in a program, so every small window in the tray shares this one.

use std::cell::Cell;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use slint::ComponentHandle;
use slint::winit_030::winit::dpi::{PhysicalPosition, PhysicalSize};
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::winit::event_loop::EventLoop;
use slint::winit_030::winit::platform::windows::{Color, CornerPreference, EventLoopBuilderExtWindows, WindowAttributesExtWindows, WindowExtWindows};
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::winit::window::Theme;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{ClientToScreen, GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromWindow};
use windows::Win32::System::Memory::{HEAP_INFORMATION_CLASS, HeapSetInformation};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Leave time to see a new action before a second press can take it.
pub const SECOND_PRESS: Duration = Duration::from_millis(700);

/// Message times and uptime use the same wrapping Windows clock. A queued press
/// can be older than the first frame even if it arrives much later.
pub fn now_ms() -> i32 {
    unsafe { windows::Win32::System::SystemInformation::GetTickCount() as i32 }
}

pub fn sent_ms() -> i32 {
    unsafe { if InSendMessage().as_bool() { now_ms() } else { GetMessageTime() } }
}

pub fn after_pause(sent: i32, since: i32) -> bool {
    sent.wrapping_sub(since) >= SECOND_PRESS.as_millis() as i32
}

// One Search surface per UI thread. A callback from an old question can
// only stamp its own clock.
thread_local! {
    static CLEAR: std::cell::RefCell<Option<std::rc::Rc<Cell<Option<i32>>>>> = const { std::cell::RefCell::new(None) };
}

/// Called on RedrawRequested. Like the popup's drawing measurements, take
/// the time just after Slint returns from drawing.
pub fn clear_frame(asking: bool) {
    CLEAR.with_borrow_mut(|slot| {
        if !asking {
            *slot = None;
        } else if slot.is_none() {
            let since = std::rc::Rc::new(Cell::new(None));
            *slot = Some(since.clone());
            slint::Timer::single_shot(Duration::ZERO, move || since.set(Some(now_ms())));
        }
    });
}

/// Only the mouse goes through this. Count the down event, even when the
/// release comes much later. An ignored click starts the quiet interval again.
pub fn clear_press() -> bool {
    CLEAR.with_borrow(|slot| {
        let Some(clock) = slot else { return false };
        let Some(since) = clock.get() else { return false };
        let Some(sent) = pressed_ms() else { return false };
        if after_pause(sent, since) { return true; }
        if sent.wrapping_sub(since) > 0 { clock.set(Some(sent)); }
        false
    })
}

#[test]
fn second_press_uses_message_time_across_the_windows_clock_wrap() {
    for start in [0_i32, i32::MAX - 5, -100] {
        assert!(!after_pause(start.wrapping_sub(20), start));
        assert!(!after_pause(start.wrapping_add(699), start));
        assert!(after_pause(start.wrapping_add(700), start));
    }
}

/// After a press that deleted, ended, or confirmed something, the next tap is ignored if it was sent before he could have seen what
/// the first one did. A double tap on Forget took two copies, and one on "Clear everything" answered its own question.
///
/// Decision (29 December 2026): it goes by when the tap was sent, so a freeze can't get around it. On the touch layout something
/// else slides under the finger, so there it's a tap anywhere. In the ordinary windows it's one on the same spot, and only a tap,
/// never a key.
#[derive(Clone, Copy)]
struct Decided { since: i32, at: Option<(i32, i32)>, anywhere: bool, drawn: bool }

/// How far apart two taps of one finger land, in the screen's pixels.
const SAME_SPOT: i32 = 40;

impl Decided {
    fn ignores(self, sent: i32, at: (i32, i32)) -> bool {
        let same = |was: (i32, i32)| (was.0 - at.0).abs() <= SAME_SPOT && (was.1 - at.1).abs() <= SAME_SPOT;
        !after_pause(sent, self.since) && (self.anywhere || self.at.is_some_and(same))
    }
}

thread_local! {
    static DECIDED: Cell<Option<Decided>> = const { Cell::new(None) };
    /// Where the last tap was, on the screen.
    static TAP: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
    /// The rest of a tap that's ignored goes the same way: the mouse's button, or the finger with this number.
    static IGNORED: Cell<(bool, Option<u16>)> = const { Cell::new((false, None)) };
    /// What's down now, as the message that will say it was let go, and when it went down.
    static HELD: Cell<Option<(u32, i32)>> = const { Cell::new(None) };
}

/// Something was just deleted, ended, or confirmed, or a question to confirm it took the button's place.
pub fn decided(anywhere: bool) {
    DECIDED.set(Some(Decided { since: now_ms(), at: TAP.get(), anywhere, drawn: false }));
}

/// The time counts from when he can see it.
fn decision_drawn() {
    let Some(it) = DECIDED.get().filter(|d| !d.drawn) else { return };
    DECIDED.set(Some(Decided { drawn: true, ..it }));
    slint::Timer::single_shot(Duration::ZERO, || {
        if let Some(it) = DECIDED.get() { DECIDED.set(Some(Decided { since: now_ms(), ..it })); }
    });
}

/// Whether this message belongs to a tap that does nothing.
fn ignored(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> bool {
    let (mouse, finger) = IGNORED.get();
    let id = w.0 as u16;
    match msg {
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_POINTERDOWN => {
            let mut at = POINT { x: l.0 as i16 as i32, y: (l.0 >> 16) as i16 as i32 };
            // A finger's place is on the screen already.
            // SAFETY: our own window, and a point of our own.
            if msg != WM_POINTERDOWN { unsafe { let _ = ClientToScreen(hwnd, &mut at); } }
            let (at, sent) = ((at.x, at.y), sent_ms());
            let ignore = DECIDED.get().is_some_and(|d| d.ignores(sent, at));
            if msg == WM_POINTERDOWN { IGNORED.set((mouse, if ignore { Some(id) } else { finger.filter(|&f| f != id) })); }
            else { IGNORED.set((ignore, finger)); }
            if !ignore {
                DECIDED.set(None);
                TAP.set(Some(at));
                HELD.set(Some((if msg == WM_POINTERDOWN { WM_POINTERUP } else { WM_LBUTTONUP }, sent)));
            }
            ignore
        }
        WM_LBUTTONUP if mouse => { IGNORED.set((false, finger)); true }
        WM_POINTERUP if finger == Some(id) => { IGNORED.set((mouse, None)); true }
        WM_POINTERUPDATE if finger == Some(id) => true,
        WM_KEYDOWN if matches!(w.0, 13 | 32) && l.0 & 1 << 30 == 0 => { HELD.set(Some((WM_KEYUP, sent_ms()))); false }
        _ => false,
    }
}

/// For a button that has to be held: he let go before the time was up, and only the message that says so is still waiting. While
/// this window can't answer, the clock goes on without him.
pub fn let_go_early(seconds: i32) -> bool {
    let Some((up, since)) = HELD.get() else { return false };
    let mut m = MSG::default();
    // SAFETY: Windows writes one message of plain numbers, and it stays in the line.
    unsafe { PeekMessageW(&mut m, None, up, up, PM_NOREMOVE) }.as_bool() && short(m.time as i32, since, seconds)
}

fn short(up: i32, down: i32, seconds: i32) -> bool { up.wrapping_sub(down) < seconds * 1000 }

#[test]
fn a_second_tap_right_after_a_decision_does_nothing() {
    let since = i32::MAX - 100; // also across the clock's wrap
    let seen = |anywhere| Decided { since, at: Some((500, 300)), anywhere, drawn: true };
    let sent = |ms: i32| since.wrapping_add(ms);
    for anywhere in [false, true] {
        assert!(seen(anywhere).ignores(sent(250), (512, 290)));
        assert!(seen(anywhere).ignores(sent(-2000), (500, 300)), "sent during a freeze, before what it would land on was there");
        assert!(!seen(anywhere).ignores(sent(700), (500, 300)));
        assert_eq!(seen(anywhere).ignores(sent(250), (900, 300)), anywhere, "somewhere else");
    }
    assert!(!Decided { at: None, ..seen(false) }.ignores(sent(1), (500, 300)));
}

#[test]
fn a_hold_goes_by_when_he_let_go() {
    let down = i32::MAX - 300;
    assert!(short(down.wrapping_add(400), down, 1));
    assert!(!short(down.wrapping_add(1000), down, 1));
    assert!(short(down.wrapping_add(1000), down, 3));
}

// Winit can queue input during a nested event loop. A stamp belongs to one
// dispatch, on one of our own windows. Once consumed, it cannot be borrowed
// by a buffered event delivered while the same window procedure unwinds.
#[derive(Clone, Copy, PartialEq)]
enum Press { Mouse, Enter, Space }

thread_local! {
    static DISPATCH: Cell<Option<(isize, Press, i32)>> = const { Cell::new(None) };
    static KEY: Cell<Option<(isize, Press, i32)>> = const { Cell::new(None) };
    static DOWN: Cell<Option<(isize, i32)>> = const { Cell::new(None) };
    static CURRENT: Cell<Option<Option<i32>>> = const { Cell::new(None) };
}

unsafe extern "system" fn on_input(
    hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, _: usize, _: usize,
) -> LRESULT {
    if ignored(hwnd, msg, w, l) { return LRESULT(0); }
    let id = hwnd.0 as isize;
    let press = match msg {
        WM_LBUTTONDOWN => Some((id, Press::Mouse, sent_ms())),
        WM_KEYDOWN | WM_SYSKEYDOWN if matches!(w.0, 13 | 32) => {
            let at = sent_ms();
            // Winit sometimes finishes translating a key on the following WM_CHAR.
            let key = if w.0 == 13 { Press::Enter } else { Press::Space };
            KEY.set(Some((id, key, at)));
            Some((id, key, at))
        }
        WM_CHAR | WM_SYSCHAR if matches!(w.0, 13 | 32) => {
            KEY.take().filter(|&(window, _, _)| window == id)
        }
        WM_KILLFOCUS | WM_NCDESTROY => {
            KEY.set(None);
            DOWN.set(None);
            None
        }
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => { KEY.set(None); None }
        _ => None,
    };
    let outer = DISPATCH.replace(press);
    let previous = CURRENT.take();
    // SAFETY: pass every other message through unchanged on its owning UI thread.
    let result = unsafe { windows::Win32::UI::Shell::DefSubclassProc(hwnd, msg, w, l) };
    CURRENT.set(previous);
    DISPATCH.set(outer);
    result
}

#[derive(Default)]
pub struct Presses(Option<isize>);

impl Presses {
    pub fn event(&mut self, window: &slint::Window, event: &WindowEvent) {
        use slint::winit_030::winit::event::{ElementState, MouseButton};
        use slint::winit_030::winit::keyboard::{Key, NamedKey};
        if self.0.is_none() && let Some(id) = number(window) {
            // SAFETY: this is our own winit window and thread. No pointer to app state is retained.
            if unsafe { windows::Win32::UI::Shell::SetWindowSubclass(HWND(id as *mut _), Some(on_input), 1, 0) }.as_bool() {
                self.0 = Some(id);
            }
        }
        let take = |kind| DISPATCH.take().filter(|&(id, k, _)| Some(id) == self.0 && k == kind);
        CURRENT.set(None);
        match event {
            WindowEvent::RedrawRequested => decision_drawn(),
            WindowEvent::MouseInput { button: MouseButton::Left, state: ElementState::Pressed, .. } => {
                DOWN.set(take(Press::Mouse).map(|(id, _, t)| (id, t)));
                CURRENT.set(Some(DOWN.get().map(|(_, t)| t)));
            }
            WindowEvent::MouseInput { button: MouseButton::Left, state: ElementState::Released, .. } => {
                CURRENT.set(Some(DOWN.take().filter(|(id, _)| Some(*id) == self.0).map(|(_, t)| t)));
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed && event.logical_key == Key::Named(NamedKey::Enter) => {
                KEY.set(None);
                CURRENT.set(Some(take(Press::Enter).map(|(_, _, at)| at)));
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed
                && (event.logical_key == Key::Named(NamedKey::Space) || event.logical_key == Key::Character(" ".into())) => {
                KEY.set(None);
                CURRENT.set(Some(take(Press::Space).map(|(_, _, at)| at)));
            }
            WindowEvent::Focused(false) => { DOWN.set(None); KEY.set(None); }
            _ => {}
        }
    }
}

/// None means a buffered key or click without its own dispatch. It cannot
/// answer a guarded question. Accessible actions do not need a mouse event.
pub fn pressed_ms() -> Option<i32> {
    CURRENT.get().unwrap_or_else(|| Some(sent_ms()))
}

/// Clipboard hands focus back to its list after Done, Turn on or Turn off.
/// Only the next press of that same key can ask this question. Changes of
/// focus, a click or a different key already cancel it in ClipBody.
pub fn key_wait() -> impl Fn(bool) -> bool {
    let first = Cell::new(None);
    move |start| {
        if start {
            first.set(Some((std::time::Instant::now(), now_ms())));
            return false;
        }
        let Some((at, since)) = first.take() else { return false };
        match CURRENT.get() {
            Some(sent) => sent.is_some_and(|t| after_pause(t, since)),
            None => at.elapsed() >= SECOND_PRESS, // in-memory controls
        }
    }
}

/// A popup gets input here. A page gets it over the pipe, with the number
/// of the reply it is about to make. Off-screen tests have no Windows loop.
#[derive(Clone, Copy, Default)]
pub enum Input {
    #[default]
    Offscreen,
    Window,
    Page { sent: Option<i32>, serial: u64 },
}

pub enum Change {
    Offscreen(std::time::Instant),
    Window(std::rc::Rc<Cell<Option<i32>>>),
    Page { serial: u64, since: Option<i32> },
}

impl Input {
    pub fn changed(self) -> Change {
        match self {
            Self::Offscreen => Change::Offscreen(std::time::Instant::now()),
            Self::Window => Change::Window(Default::default()),
            Self::Page { serial, .. } => Change::Page { serial, since: None },
        }
    }

    pub fn too_soon(self, change: &Change) -> bool {
        self.before(change, SECOND_PRESS)
    }

    pub fn before(self, change: &Change, delay: Duration) -> bool {
        let early = |sent: i32, since| sent.wrapping_sub(since) < delay.as_millis() as i32;
        match (self, change) {
            (Self::Offscreen, Change::Offscreen(at)) => at.elapsed() < delay,
            (Self::Window, Change::Window(at)) => at.get().is_none_or(|t| pressed_ms().is_none_or(|sent| early(sent, t))),
            (Self::Page { sent: Some(sent), .. }, Change::Page { since: Some(t), .. }) => early(sent, *t),
            _ => true,
        }
    }
}

impl Change {
    pub fn drawing(&self) {
        if let Self::Window(clock) = self && clock.get().is_none() {
            let clock = clock.clone();
            slint::Timer::single_shot(Duration::ZERO, move || {
                if clock.get().is_none() { clock.set(Some(now_ms())); }
            });
        }
    }

    /// A newer reply may be the first one actually painted. Don't reset
    /// the clock on subsequent repaints, thumbnail arrivals, or refreshes.
    pub fn painted(&mut self, frame: Option<(u64, i32)>) {
        if let Self::Page { serial, since } = self && let Some((shown, at)) = frame && shown >= *serial {
            since.get_or_insert(at);
        }
    }
}

/// Started or not, and why not.
static STAGE: OnceLock<Arc<Stage>> = OnceLock::new();

#[derive(Default)]
struct Stage {
    result: Mutex<Option<Result<(), String>>>,
    changed: Condvar,
}

impl Stage {
    fn complete(&self, result: Result<(), String>) {
        *self.result.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
        self.changed.notify_all();
    }

    fn wait(&self, limit: Duration) -> Result<(), String> {
        let state = self.result.lock().unwrap_or_else(|e| e.into_inner());
        let (answer, _) = self.changed.wait_timeout_while(state, limit, |s| s.is_none())
            .unwrap_or_else(|e| e.into_inner());
        // A caller's timeout says nothing about the one UI thread. It can
        // still finish selecting its backend, and later callers must see it.
        answer.clone().unwrap_or_else(|| Err("the windows' thread didn't start".into()))
    }
}

#[test]
fn late_start_is_ready_for_the_next_caller() {
    let stage = Stage::default();
    assert!(stage.wait(Duration::ZERO).is_err());
    stage.complete(Ok(()));
    assert_eq!(stage.wait(Duration::ZERO), Ok(()));
}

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
    prepare(Duration::ZERO);
    STAGE.get().unwrap().wait(Duration::from_secs(10))
}

/// Start once without waiting. The hidden-desktop test can delay backend
/// selection without introducing a test switch in the installed program.
pub fn prepare(delay: Duration) {
    STAGE.get_or_init(|| {
        let stage = Arc::new(Stage::default());
        let worker = stage.clone();
        let thread = std::thread::Builder::new().name("small-windows".into()).spawn(move || {
            if !delay.is_zero() { std::thread::sleep(delay); }
            let ready = select();
            let ok = ready.is_ok();
            worker.complete(ready);
            if ok {
                let _ = slint::run_event_loop_until_quit();
            }
        });
        if let Err(e) = thread { stage.complete(Err(e.to_string())); }
        stage
    });
}

/// The theme has changed, so colour every small window that's made. If none ever was, there's nothing to do, and this doesn't
/// start the thread.
pub fn repaint() {
    let up = STAGE.get().is_some_and(|s| matches!(&*s.result.lock().unwrap_or_else(|e| e.into_inner()), Some(Ok(()))));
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
    listen_with_pointer(window, lost, drawn, || {});
}

/// Watch the start of a press without taking it from the button or text box under it.
pub fn pointer_press(event: &WindowEvent) -> bool {
    use slint::winit_030::winit::event::{ElementState, Touch, TouchPhase};
    matches!(event, WindowEvent::MouseInput { state: ElementState::Pressed, .. }
        | WindowEvent::MouseWheel { .. } | WindowEvent::Touch(Touch { phase: TouchPhase::Started, .. }))
}

pub fn listen_with_pointer(window: &slint::Window, lost: impl Fn() + Clone + 'static, drawn: fn(), pointer: fn()) {
    let had = Cell::new(false);
    let mut presses = Presses::default();
    window.on_winit_window_event(move |window, event| {
        presses.event(window, event);
        if pointer_press(event) { pointer(); }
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
    pub fn fits(&self, inside: f32, trouble: f32) -> usize {
        // The error grows the window if there's room below it. The footer and pins stay inside.
        let most = self.most.min(self.room - trouble) - inside;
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
    fn an_error_only_costs_rows_when_the_window_cannot_grow() {
        let mut s = shape(1920, 1080, 1.25);
        let inside = 3.2 * s.rem;
        let error = LINE * s.rem;
        assert_eq!(s.fits(inside, error), s.fits(inside, 0.0));
        s.room = s.most;
        assert_eq!(s.fits(inside, error) + 1, s.fits(inside, 0.0));
    }

    #[test]
    fn as_drawn_and_always_on_the_screen() {
        // The mockup's own numbers.
        let s = shape(1240, 640, 1.0);
        assert_eq!((s.rem, s.wide, s.fits(0.0, 0.0)), (14.0, 924.0, 11));
        assert_eq!(s.place(), [158, 58]);
        assert_eq!(shape(2560, 1440, 1.0).rem, 18.0);
        for (w, h) in [(1240, 640), (1920, 1080), (2560, 1440)] {
            for scale in [1.0, 1.25, 1.5, 2.0] {
                let s = shape(w, h, scale);
                let ([x, y], [wide, tall]) = (s.place(), s.pixels(s.most));
                assert!(x > 0 && x + wide as i32 <= w && y > 0 && y + tall as i32 <= h - (48.0 * scale) as i32, "{w}x{h} at {scale}: {s:?}");
                assert!(s.fits(0.0, 0.0) >= 2, "{w}x{h} at {scale} has room for {}", s.fits(0.0, 0.0));
            }
        }
        // A second screen to the left.
        let left = Screen { at: [-1920, 200], size: [1920, 1080], work_bottom: 1232, scale: 1.0 };
        assert!(Shape::new(left, 66.0, 36.0).place()[0] < 0);
    }
}
