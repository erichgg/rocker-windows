//! The dock as one of Windows' app bars. That's the documented way to keep a strip of the screen, and it's also how
//! Windows tells us a full-screen app has opened or closed. So the dock registers whether it keeps a strip or not.
//!
//! - It registers in both modes. With "Always show the dock" on it keeps 96 at the bottom, and off it keeps nothing.
//! - Explorer can take half a second to answer, so all of this is on a thread of its own, which sleeps otherwise.
//! - The same strip is never sent twice, because Windows answers a strip with news that would send it again.
//! - After the screen changes, it's taken away and made again. Windows keeps the old screen's numbers.
//!
//! `step` is PixelPerch's (`src/taskbar/appbar.rs` at commit 0137615, MIT, Copyright (c) 2026 Rover1218). The own
//! thread is wisp's idea (`src/dock/space.rs:88-90`), and remaking after a screen change is PowerToys'
//! (`DockWindow.xaml.cs:702-707`). The notice is in dock/COPIED.md.
//!
//! Nothing here sets the screen's free space by hand.

use std::sync::mpsc::{Receiver, Sender, channel};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{ABE_BOTTOM, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, ABN_FULLSCREENAPP, APPBARDATA};

// A single route for both reservations and taskbar state. The icon host
// supplies its Explorer-only replacement at this import.
pub(crate) use windows::Win32::UI::Shell::SHAppBarMessage as send;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

use crate::model::Rect;
use crate::wide;

/// What to tell Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// It already knows.
    Nothing,
    /// Keep this strip.
    Hold(Rect),
    /// Keep nothing any more.
    Release,
}

/// From the strip Windows keeps for us to the one it should. An unchanged strip sends nothing, so its answer can't
/// loop.
pub fn step(held: Option<Rect>, want: Option<Rect>) -> Step {
    match (held, want) {
        (h, Some(w)) if h == Some(w) => Step::Nothing,
        (_, Some(w)) => Step::Hold(w),
        (Some(_), None) => Step::Release,
        (None, None) => Step::Nothing,
    }
}

/// Windows' side of it. The real one is `Explorer`, and tests use one that writes down what it was asked.
pub trait Shell {
    /// False when there's no shell to register with.
    fn register(&mut self) -> bool;
    /// Ask for a strip. Windows may move it, to stand clear of its own taskbar, and the strip it gives comes back.
    fn hold(&mut self, strip: Rect) -> Rect;
    fn remove(&mut self);
}

/// Our registration, and what Windows keeps for it.
pub struct Bar<S: Shell> {
    pub shell: S,
    registered: bool,
    /// What was asked for, and what Windows gave.
    held: Option<(Rect, Rect)>,
}

impl<S: Shell> Bar<S> {
    pub fn new(shell: S) -> Bar<S> {
        Bar { shell, registered: false, held: None }
    }

    /// The strip Windows keeps for us now.
    pub fn given(&self) -> Option<Rect> {
        self.held.map(|(_, given)| given)
    }

    /// Make it so: registered, and keeping `want` or nothing.
    pub fn set(&mut self, want: Option<Rect>) {
        if !self.registered {
            self.registered = self.shell.register();
            self.held = None;
        }
        if !self.registered {
            return;
        }
        match step(self.held.map(|(asked, _)| asked), want) {
            Step::Nothing => {}
            Step::Hold(strip) => self.held = Some((strip, self.shell.hold(strip))),
            // There's no message for "keep nothing". Leaving and coming back does it, and stays registered.
            Step::Release => {
                self.shell.remove();
                self.held = None;
                self.registered = self.shell.register();
            }
        }
    }

    /// The screen changed size, or Explorer started again and has forgotten us: take it away and make it again.
    pub fn again(&mut self, want: Option<Rect>) {
        self.leave();
        self.set(want);
    }

    pub fn leave(&mut self) {
        if self.registered {
            self.shell.remove();
        }
        (self.registered, self.held) = (false, None);
    }
}

/// What the dock's own thread asks of the bar's thread.
pub enum Ask {
    Set(Option<Rect>),
    Again(Option<Rect>),
    Leave,
}

/// The message the bar's thread posts to the dock's window when Windows says a full-screen app opened (wParam 1) or
/// closed (wParam 0) on this screen.
pub const WM_FULL: u32 = WM_APP + 21;
const WM_NEWS: u32 = WM_APP + 22;
const WM_ASK: u32 = WM_APP + 23;
const WM_DEFERRED: u32 = WM_APP + 97;

/// The real shell: Explorer, by the documented messages.
struct Explorer {
    window: HWND,
}

impl Explorer {
    fn data(&self, strip: Rect) -> APPBARDATA {
        APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: self.window,
            uCallbackMessage: WM_NEWS,
            uEdge: ABE_BOTTOM,
            rc: RECT { left: strip.x, top: strip.y, right: strip.right(), bottom: strip.bottom() },
            lParam: LPARAM(0),
        }
    }
}

impl Shell for Explorer {
    fn register(&mut self) -> bool {
        let mut d = self.data(Rect::default());
        // Safety: a documented message to the shell about our own window, with a struct of the size it says.
        unsafe { send(ABM_NEW, &mut d) != 0 }
    }

    fn hold(&mut self, strip: Rect) -> Rect {
        let mut d = self.data(strip);
        // Safety: as above. Windows first says where a strip this size may go, clear of its own taskbar, and is then
        // told the strip is taken. It moves the bottom edge up, so the height is put back before the second message.
        unsafe {
            send(ABM_QUERYPOS, &mut d);
            d.rc.top = d.rc.bottom - strip.h;
            send(ABM_SETPOS, &mut d);
        }
        Rect::new(d.rc.left, d.rc.top, d.rc.right - d.rc.left, d.rc.bottom - d.rc.top)
    }

    fn remove(&mut self) {
        let mut d = self.data(Rect::default());
        // Safety: as above. Harmless when Windows keeps nothing for this window.
        unsafe {
            send(ABM_REMOVE, &mut d);
        }
    }
}

/// The dock's handle on the bar's thread.
pub struct Thread {
    to: Sender<Ask>,
    window: isize,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Thread {
    /// Give the strip back and end the thread, waiting until it has. Called as the dock ends, so Windows is told
    /// before the program is gone.
    pub fn leave(mut self) {
        self.ask(Ask::Leave);
        if let Some(thread) = self.thread.take() {
            // Explorer may be stuck in an app-bar call. Never trap
            // shutdown or a watcher acknowledgement behind that call.
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::{Foundation::{HANDLE, WAIT_OBJECT_0}, System::Threading::WaitForSingleObject};
            if unsafe { WaitForSingleObject(HANDLE(thread.as_raw_handle()), 250) } == WAIT_OBJECT_0 {
                let _ = thread.join();
            }
        }
    }

    pub fn ask(&self, ask: Ask) {
        if self.to.send(ask).is_ok() {
            // Safety: posts a wake-up to the bar thread's own window.
            unsafe {
                let _ = PostMessageW(Some(HWND(self.window as *mut _)), WM_ASK, WPARAM(0), LPARAM(0));
            }
        }
    }
}

thread_local! {
    static HERE: std::cell::RefCell<Option<(Bar<Explorer>, Receiver<Ask>, isize)>> = const { std::cell::RefCell::new(None) };
}

unsafe extern "system" fn proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_ASK => {
            HERE.with_borrow_mut(|here| {
                let Some((bar, asks, _)) = here else { return };
                while let Ok(ask) = asks.try_recv() {
                    match ask {
                        Ask::Set(want) => bar.set(want),
                        Ask::Again(want) => bar.again(want),
                        Ask::Leave => {
                            bar.leave();
                            // Safety: ends this thread's own loop.
                            unsafe { PostQuitMessage(0) };
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_NEWS => {
            // Explorer can send a notification synchronously from inside
            // SHAppBarMessage while WM_ASK still owns the registration.
            if wparam.0 as u32 == ABN_FULLSCREENAPP {
                unsafe { let _ = PostMessageW(Some(window), WM_DEFERRED, wparam, lparam); }
            }
            LRESULT(0)
        }
        WM_DEFERRED => {
            if wparam.0 as u32 == ABN_FULLSCREENAPP {
                let dock = HERE.with_borrow(|here| here.as_ref().map(|h| h.2));
                if let Some(dock) = dock {
                    // Safety: posts one number to the dock's own window on its own thread.
                    unsafe {
                        let _ = PostMessageW(Some(HWND(dock as *mut _)), WM_FULL, WPARAM((lparam.0 != 0) as usize), LPARAM(0));
                    }
                }
            }
            LRESULT(0)
        }
        // Safety: everything else is Windows' own to answer.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// Start the bar's thread. `dock` is the window that gets `WM_FULL`. `None` if the thread's window couldn't be made.
pub fn start(dock: isize, class: &str) -> Option<Thread> {
    let (to, asks) = channel::<Ask>();
    let (said, hear) = channel::<isize>();
    let class = wide(&format!("{class}Bar"));
    let thread = std::thread::Builder::new()
        .name("rocker-dock-bar".into())
        // It makes one window and runs a few lines. Room is set aside but only what it touches is used.
        .stack_size(256 * 1024)
        .spawn(move || {
            // Safety: one window class and one window that is never shown, both this thread's own, then a plain
            // message loop that sleeps until Windows or the dock has something to say.
            unsafe {
                let module = GetModuleHandleW(None).unwrap_or_default();
                let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: module.into(), lpszClassName: PCWSTR(class.as_ptr()), ..Default::default() };
                RegisterClassW(&wc);
                let made = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, PCWSTR(class.as_ptr()), PCWSTR(class.as_ptr()), WS_POPUP, 0, 0, 0, 0, None, None, Some(module.into()), None);
                let Ok(window) = made else {
                    let _ = said.send(0);
                    return;
                };
                HERE.set(Some((Bar::new(Explorer { window }), asks, dock)));
                let _ = said.send(window.0 as isize);
                let mut message = MSG::default();
                while GetMessageW(&mut message, None, 0, 0).as_bool() {
                    DispatchMessageW(&message);
                }
                let _ = DestroyWindow(window);
            }
        })
        .ok()?;
    let window = hear.recv_timeout(std::time::Duration::from_secs(2)).ok().filter(|w| *w != 0)?;
    Some(Thread { to, window, thread: Some(thread) })
}

/// The strip "Always show the dock" keeps: one fixed height for both looks.
pub fn strip(screen: Rect, scale: f32) -> Rect {
    let high = (crate::scene::STRIP * scale).round() as i32;
    Rect::new(screen.x, screen.bottom() - high, screen.w, high)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STRIP: Rect = Rect::new(0, 984, 1920, 96);

    /// A shell that writes down what it was asked, and has a taskbar 48 high at the bottom.
    #[derive(Default)]
    struct Fake {
        said: Vec<String>,
        gone: bool,
    }

    impl Shell for Fake {
        fn register(&mut self) -> bool {
            self.said.push("new".into());
            !self.gone
        }

        fn hold(&mut self, strip: Rect) -> Rect {
            self.said.push(format!("hold {}", strip.y));
            Rect { y: strip.y - 48, ..strip }
        }

        fn remove(&mut self) {
            self.said.push("remove".into());
        }
    }

    #[test]
    fn a_new_strip_is_held_and_an_unchanged_one_sends_nothing() {
        assert_eq!(step(None, Some(STRIP)), Step::Hold(STRIP));
        assert_eq!(step(Some(STRIP), Some(STRIP)), Step::Nothing);
        assert_eq!(step(None, None), Step::Nothing);
        let moved = Rect { y: 900, ..STRIP };
        assert_eq!(step(Some(STRIP), Some(moved)), Step::Hold(moved));
        assert_eq!(step(Some(STRIP), None), Step::Release);
    }

    #[test]
    fn it_registers_in_both_modes_and_keeps_a_strip_only_when_asked() {
        let mut bar = Bar::new(Fake::default());
        bar.set(None);
        assert_eq!(bar.shell.said, ["new"], "registered, which is what brings full-screen news, and keeping nothing");
        assert_eq!(bar.given(), None);
        bar.set(Some(STRIP));
        assert_eq!(bar.shell.said, ["new", "hold 984"]);
        assert_eq!(bar.given(), Some(Rect { y: 936, ..STRIP }), "Windows moved it clear of its own taskbar");
    }

    #[test]
    fn the_same_strip_is_never_sent_twice() {
        let mut bar = Bar::new(Fake::default());
        bar.set(Some(STRIP));
        bar.set(Some(STRIP));
        bar.set(Some(STRIP));
        assert_eq!(bar.shell.said, ["new", "hold 984"]);
    }

    #[test]
    fn turning_always_show_off_gives_the_strip_back_and_stays_registered() {
        let mut bar = Bar::new(Fake::default());
        bar.set(Some(STRIP));
        bar.set(None);
        assert_eq!(bar.shell.said, ["new", "hold 984", "remove", "new"]);
        assert_eq!(bar.given(), None);
        bar.set(None);
        assert_eq!(bar.shell.said.len(), 4, "and nothing more is sent");
    }

    #[test]
    fn after_a_screen_change_it_is_taken_away_and_made_again() {
        let mut bar = Bar::new(Fake::default());
        bar.set(Some(STRIP));
        let bigger = Rect::new(0, 1344, 2560, 96);
        bar.again(Some(bigger));
        assert_eq!(bar.shell.said, ["new", "hold 984", "remove", "new", "hold 1344"]);
        // The same for the mode that keeps nothing.
        let mut bar = Bar::new(Fake::default());
        bar.set(None);
        bar.again(None);
        assert_eq!(bar.shell.said, ["new", "remove", "new"]);
    }

    #[test]
    fn with_no_shell_to_register_with_nothing_is_held_and_it_tries_again_next_time() {
        let mut bar = Bar::new(Fake { gone: true, ..Default::default() });
        bar.set(Some(STRIP));
        assert_eq!((bar.shell.said.clone(), bar.given()), (vec!["new".to_string()], None));
        bar.shell.gone = false;
        bar.set(Some(STRIP));
        assert_eq!(bar.shell.said, ["new", "new", "hold 984"]);
        bar.leave();
        bar.leave();
        assert_eq!(bar.shell.said.last().map(String::as_str), Some("remove"));
        assert_eq!(bar.shell.said.iter().filter(|s| *s == "remove").count(), 1);
    }

    #[test]
    fn the_strip_is_ninety_six_at_the_bottom() {
        assert_eq!(strip(Rect::new(0, 0, 2560, 1440), 1.0), Rect::new(0, 1392, 2560, 48));
        assert_eq!(strip(Rect::new(0, 0, 2560, 1440), 1.5), Rect::new(0, 1368, 2560, 72));
    }
}
