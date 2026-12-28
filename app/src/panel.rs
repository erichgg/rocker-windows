//! The small panel over the tray icon, and how both windows look to Windows: their icon, title bar, and corners.

use rocker_theme::{Look, Rgb, Tool};
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::winit::platform::windows::{Color, CornerPreference, WindowAttributesExtWindows, WindowExtWindows};
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::winit::window::{Icon, Theme};
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{ComponentHandle, Image, PhysicalPosition, PhysicalSize, PlatformError, SharedPixelBuffer};
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, ReleaseCapture, VK_LBUTTON, VK_RBUTTON};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::{Desk, DeskWindow, Volume};
use desk_mic::screens::Handle as PanelAnchor;

/// The space kept between the panel and the taskbar or the edge of the screen.
const GAP: f32 = 10.0;

fn colour(c: Rgb) -> Color {
    Color::from_rgb(c.0, c.1, c.2)
}

/// Our own icon at the size Windows wants, because a big picture shrunk to 16 pixels is a blur. The small one is for our own
/// title bar, and the big one is for the taskbar and Alt+Tab, which can be light while the window is dark.
fn icons(look: &Look) -> [Option<Icon>; 2] {
    let icon = |on_dark, size: SYSTEM_METRICS_INDEX| {
        let icon = rocker_theme::icon(Tool::Rocker, look, on_dark, unsafe { GetSystemMetrics(size) } as u32);
        Icon::from_rgba(icon.rgba, icon.size, icon.size).ok()
    };
    #[cfg(not(feature = "released"))]
    if desk_control::fake::on() {
        return [icon(look.colours.dark, SM_CXSMICON), icon(look.colours.dark, SM_CXICON)];
    }
    [icon(look.colours.dark, SM_CXSMICON), icon(!rocker_theme::light_taskbar(), SM_CXICON)]
}

/// Before a window is made. It's born with these, so the plain Windows icon never shows, not even for a moment.
pub fn dress(small: bool) -> Result<(), PlatformError> {
    // try_it.rs has a screen of its own.
    if cfg!(feature = "try") {
        return Ok(());
    }
    slint::BackendSelector::new()
        .with_winit_window_attributes_hook(move |window| {
            let look = rocker_theme::now();
            let (p, [small_icon, big_icon]) = (&look.colours, icons(&look));
            let window = window
                .with_window_icon(small_icon)
                .with_taskbar_icon(big_icon)
                .with_theme(Some(if p.dark { Theme::Dark } else { Theme::Light }))
                .with_title_background_color(Some(colour(p.title)))
                .with_title_text_color(colour(p.ink));
            if !small {
                return window;
            }
            window.with_skip_taskbar(true).with_corner_preference(CornerPreference::Round).with_border_color(Some(colour(p.line)))
        })
        .select()
}

/// Colours it now and each time the theme changes: what's in it, and what Windows draws round it.
pub fn follow_theme(ui: &DeskWindow, small: bool) {
    rocker_theme::wear!(*ui, crate::T);
    let window = ui.as_weak();
    let text = std::cell::Cell::new(rocker_theme::now().text);
    rocker_theme::follow(Box::new(move |look| {
        let Some(ui) = window.upgrade() else { return false };
        let was = text.replace(look.text);
        if !small && was != look.text {
            grow(&ui, look.text / was);
        }
        // Twice the size, so it's still sharp when Windows is scaled up. The title bar shows it at 16.
        let scale = ui.window().scale_factor();
        let mark = rocker_theme::icon(Tool::Rocker, look, look.colours.dark, (16.0 * scale).round() as u32);
        ui.global::<Desk>().set_mark(Image::from_rgba8(SharedPixelBuffer::clone_from_slice(&mark.rgba, mark.size, mark.size)));
        let pc = ui.global::<crate::Pc>();
        pc.set_version(pc.get_version().wrapping_add(1)); // its graphs are painted, so they're painted again
        ui.window().with_winit_window(|w| {
            let (p, [small_icon, big_icon]) = (&look.colours, icons(look));
            w.set_window_icon(small_icon);
            w.set_taskbar_icon(big_icon);
            w.set_theme(Some(if p.dark { Theme::Dark } else { Theme::Light }));
            w.set_title_background_color(Some(colour(p.title)));
            w.set_title_text_color(colour(p.ink));
            if small {
                w.set_border_color(Some(colour(p.line)));
            }
        });
        true
    }));
}

/// Bigger words need a bigger window to be bigger in, so it grows by as much as they did, as far as its screen has room. A
/// window he's made fill the screen stays as it is.
fn grow(ui: &DeskWindow, by: f32) {
    if ui.window().is_maximized() || ui.window().is_fullscreen() {
        return;
    }
    if !cfg!(feature = "try") {
        keep_to_screen(ui);
    }
    let (size, at) = (ui.window().size(), ui.window().position());
    // Never smaller than the window may be, which is what window.slint gives as its least.
    let least = [ui.get_least_wide(), ui.get_least_tall()].map(|v| (v * ui.window().scale_factor()).round() as i32);
    let [mut w, mut h] = [size.width, size.height].map(|v| (v as f32 * by).round() as i32);
    (w, h) = (w.max(least[0]), h.max(least[1]));
    // try_it.rs draws in memory, where there's no screen to stay on.
    if !cfg!(feature = "try") {
        let (work @ [left, top, right, bottom], scale) = screen((at.x + size.width as i32 / 2, at.y + size.height as i32 / 2));
        let (room, edge) = (room_on(work, scale), (EDGE * scale) as i32);
        (w, h) = (w.min((room.0 * scale) as i32), h.min((room.1 * scale) as i32));
        let to = PhysicalPosition::new(at.x.min(right - w - edge).max(left - edge), at.y.min(bottom - h - edge).max(top));
        if to != at {
            ui.window().set_position(to);
        }
    }
    ui.window().set_size(PhysicalSize::new(w as u32, h as u32));
}

/// The work area of the icon's own screen, and that screen's scaling.
fn screen((x, y): (i32, i32)) -> ([i32; 4], f32) {
    let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let (mut dpi, mut same) = (96, 96);
    unsafe {
        let point = if (x, y) == PanelAnchor::DOCK { POINT::default() } else { POINT { x, y } };
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &mut screen);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
    }
    let work = if (x, y) == PanelAnchor::DOCK { screen.rcMonitor } else { screen.rcWork };
    ([work.left, work.top, work.right, work.bottom], dpi as f32 / 96.0)
}

/// Make this window the panel, and say how tall it may get: what the icon's screen has.
pub fn room(ui: &DeskWindow, icon: (i32, i32)) -> f32 {
    ui.global::<Desk>().set_panel_only(true);
    let ([_, top, _, bottom], scale) = screen(icon);
    (bottom - top) as f32 / scale - if icon == PanelAnchor::DOCK { 90.0 + GAP } else { 2.0 * GAP }
}

/// Make what's in it fit a panel at most this tall, and give the volume what the rest leaves. It counts what's really there,
/// which changes with what's playing and what went wrong, so it's asked again each time that may have changed.
pub fn measure(ui: &DeskWindow, all: f32) {
    let (desk, volume) = (ui.global::<Desk>(), ui.global::<Volume>());
    let normal = |length: f32| length / ui.global::<crate::T>().get_rem() * 14.0;
    // Half a pixel to spare, so a panel that fits exactly is never a rounding away from needing Back and Next.
    volume.set_folded(false);
    let looks = normal(desk.get_panel_looks());
    let least = normal(ui.get_panel_least());
    let fold = desk.get_mic() && ui.global::<crate::Mic>().get_expanded() && least - looks > all - 0.5;
    volume.set_folded(fold);
    let (most, low) = fit(all - 0.5, normal(ui.get_panel_least()), looks);
    ui.set_panel_most(most);
    desk.set_panel_low(low);
    ui.invoke_scale();
    volume.set_room(all - (ui.get_panel_tall() - volume.get_panel_tall()));
}

/// How many times the normal size the words may be, and whether the looks have to go. `least` is how tall the panel is at
/// the normal size with everything in it that can't scroll. Bigger words shrink first, and then the looks go. Only a panel
/// that still doesn't fit gets words smaller than normal.
fn fit(all: f32, least: f32, looks: f32) -> (f32, bool) {
    if all >= least { (all / least, false) } else { ((all / (least - looks)).min(1.0), looks > 0.0) }
}

/// The smallest the main window may be, as window.slint has it.
pub const LEAST: (f32, f32) = (1240.0, 591.0);

/// Let the window be smaller than its least, for a screen with less room than that, so all of it can be reached.
pub fn allow(ui: &DeskWindow, wide: f32, tall: f32) {
    ui.set_least_wide(LEAST.0.min(wide));
    ui.set_least_tall(LEAST.1.min(tall));
}

/// Windows draws nothing in the edge it keeps for resizing, at the sides and below.
const EDGE: f32 = 8.0;

/// What a screen has room for, at its own scaling.
fn room_on([left, top, right, bottom]: [i32; 4], scale: f32) -> (f32, f32) {
    ((right - left) as f32 / scale, (bottom - top) as f32 / scale - EDGE)
}

/// The window's least size goes with the screen it's on, so one that's moved to a smaller screen can be made to fit there.
pub fn keep_to_screen(ui: &DeskWindow) {
    let (size, at) = (ui.window().size(), ui.window().position());
    // Where Windows puts a window that's minimised.
    if at.x <= -32000 {
        return;
    }
    let (work, scale) = screen((at.x + size.width as i32 / 2, at.y + size.height as i32 / 2));
    let (wide, tall) = room_on(work, scale);
    allow(ui, wide, tall);
}

/// The window opens at the size it likes best, unless the screen is too narrow for that. Then it opens as wide as the screen,
/// and the list down the side shows icons if it has to.
pub fn first_size(ui: &DeskWindow) {
    let (work @ [left, top, ..], scale) = screen((0, 0));
    let text = ui.global::<crate::T>().get_text();
    let (wide, tall) = ((1416.0 * text * scale) as i32, (640.0 * text * scale) as i32);
    let edge = (EDGE * scale) as i32;
    let room = room_on(work, scale);
    allow(ui, room.0, room.1);
    let (room_wide, room_tall) = ((room.0 * scale) as i32, (room.1 * scale) as i32);
    if wide + 2 * edge > room_wide || tall > room_tall {
        ui.window().set_size(PhysicalSize::new(wide.min(room_wide) as u32, tall.min(room_tall) as u32));
        ui.window().set_position(PhysicalPosition::new(left - edge, top));
    }
}

/// Put the panel by the icon, on the icon's own screen and clear of the taskbar, wherever that is. Once he's dragged it away, it
/// stays where he put it, and only moves as far as it has to when it grows past the edge of that screen.
pub fn place(ui: &DeskWindow, icon: (i32, i32)) {
    thread_local!(static PUT: std::cell::Cell<Option<(i32, i32)>> = const { std::cell::Cell::new(None) });
    let at = ui.window().position();
    let moved = PUT.get().is_some_and(|put| put != (at.x, at.y));
    let (work, scale) = screen(if moved { (at.x, at.y) } else { icon });
    let size = [ui.get_panel_wide(), ui.get_panel_tall()].map(|v| (v * scale).round() as i32);
    let (x, y) = if moved {
        within((at.x, at.y), size, work)
    } else if icon == PanelAnchor::DOCK {
        PanelAnchor::above_dock(work, scale, size)
    } else {
        beside(icon, size, work, (GAP * scale) as i32)
    };
    ui.window().set_size(PhysicalSize::new(size[0] as u32, size[1] as u32));
    ui.window().set_position(PhysicalPosition::new(x, y));
    // Where he left it still counts as moved the next time.
    if !moved {
        PUT.set(Some((x, y)));
    }
}

/// As near to where it is as it can be with all of it on the screen, and its top left corner first when it's too big for that.
fn within((x, y): (i32, i32), [w, h]: [i32; 2], [left, top, right, bottom]: [i32; 4]) -> (i32, i32) {
    (x.min(right - w).max(left), y.min(bottom - h).max(top))
}

// Winit reports both clicks separately. After opening a list, the second press
// can land on the list itself, so catch that pair before Slint dispatches it.
// Keep ordinary repeated presses (including sliders) and keyboard input intact.
#[derive(Default)]
pub(crate) struct Clicks {
    pointer: Option<(i32, i32)>,
    last: Option<(std::time::Instant, (i32, i32), [bool; 4])>,
    skip_up: bool,
}

impl Clicks {
    fn down(&mut self, at: (i32, i32), layers: [bool; 4], now: std::time::Instant) -> bool {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
        let limit = std::time::Duration::from_millis(unsafe { GetDoubleClickTime() } as u64);
        let repeat = self.last.take().is_some_and(|(when, (x, y), was)| {
            was != layers && now.duration_since(when) <= limit
                && (at.0 - x).abs() * 2 <= unsafe { GetSystemMetrics(SM_CXDOUBLECLK) }
                && (at.1 - y).abs() * 2 <= unsafe { GetSystemMetrics(SM_CYDOUBLECLK) }
        });
        if !repeat { self.last = Some((now, at, layers)); }
        self.skip_up = repeat;
        repeat
    }

    fn cancel_pair(&mut self) {
        // winit filters out WM_MOUSEMOVE at the same position. A key or a focus
        // change ends a click pair, but the next press still needs that position.
        self.last = None;
        self.skip_up = false;
    }

    pub(crate) fn repeat(&mut self, ui: &DeskWindow, event: &WindowEvent) -> bool {
        use slint::winit_030::winit::event::{ElementState, MouseButton};
        match event {
            WindowEvent::CursorMoved { position, .. } => self.pointer = Some((position.x as i32, position.y as i32)),
            WindowEvent::MouseInput { button: MouseButton::Left, state, .. } => {
                if *state == ElementState::Released { return std::mem::take(&mut self.skip_up); }
                if let Some((x, y)) = self.pointer {
                    let origin = ui.window().position();
                    let d = ui.global::<Desk>();
                    let layers = [d.get_panel() == "setup", d.get_panel_only() && ui.global::<crate::Mic>().get_expanded(),
                                  ui.global::<Volume>().get_choosing(), ui.global::<crate::Waiting>().get_choosing()];
                    return self.down((origin.x + x, origin.y + y), layers, std::time::Instant::now());
                }
            }
            WindowEvent::KeyboardInput { .. } | WindowEvent::Focused(false) | WindowEvent::MouseInput { .. } => self.cancel_pair(),
            _ => {}
        }
        false
    }
}

#[test]
fn a_key_clears_the_click_pair_and_keeps_the_pointer() {
    let (at, now) = ((1410, 335), std::time::Instant::now());
    let mut clicks = Clicks { pointer: Some(at), ..Default::default() };
    let setup = [true, false, false, false];
    assert!(!clicks.down(at, setup, now));
    clicks.cancel_pair(); // Escape closes Settings while the pointer stays over its gear.
    assert!(clicks.last.is_none());
    assert_eq!(clicks.pointer, Some(at));
    assert!(!clicks.down(clicks.pointer.unwrap(), [false; 4], now));
    assert!(clicks.down(clicks.pointer.unwrap(), setup, now));
}

#[test]
fn double_click_only_counts_once_when_a_layer_changes() {
    use std::time::{Instant, Duration};
    for i in 0..4 {
        let (mut clicks, now) = (Clicks::default(), Instant::now());
        let mut opened = [false; 4];
        opened[i] = true;
        assert!(!clicks.down((24, 25), [false; 4], now));
        assert!(clicks.down((24, 25), opened, now));
        assert!(!clicks.down((24, 25), opened, now));
        assert!(!clicks.down((24, 25), opened, now));
        assert!(!clicks.down((240, 25), [false; 4], now));
        assert!(!clicks.down((240, 25), opened, now + Duration::from_secs(6)));
    }
}

/// It closes as soon as something else is clicked. The tray hears that it was that, and not Esc, because the click may have
/// been on the icon.
pub fn close_when_left(ui: &DeskWindow) {
    let mut had_it = false;
    let panel = ui.as_weak();
    let mut clicks = Clicks::default();
    ui.window().on_winit_window_event(move |_, event| {
        if let Some(p) = panel.upgrade() && clicks.repeat(&p, event) { return EventResult::PreventDefault; }
        if let WindowEvent::Focused(now) = event {
            if had_it && !now && let Some(p) = panel.upgrade() {
                // Explorer can take focus while switching bars. That isn’t a click away.
                if p.global::<Desk>().get_dock_busy() { return EventResult::Propagate; }
                // It also loses the keyboard after Esc, when it's gone already.
                if p.window().is_visible() {
                    crate::tray::ask("left");
                }
                let _ = p.hide();
            }
            had_it |= now;
        }
        EventResult::Propagate
    });
}

/// Hand a press on an empty spot to Windows as one on the title bar, so it moves, snaps, and leaves full size as any window does.
///
/// winit has this too, but it keeps a note that it's dragging until Windows says the move has ended, and then ignores every
/// other drag. Whether Windows says so after a press that moved nothing isn't written down anywhere, so this keeps no note.
pub fn drag(ui: &DeskWindow) {
    let ui = ui.as_weak();
    // Not from inside the press itself, because the toolkit has to hear that it's over: Windows keeps the real end to itself.
    slint::Timer::single_shot(std::time::Duration::ZERO, move || {
        let Some(ui) = ui.upgrade() else { return };
        let button = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 { VK_RBUTTON } else { VK_LBUTTON };
        let end = slint::platform::WindowEvent::PointerReleased { position: Default::default(), button: slint::platform::PointerEventButton::Left };
        ui.window().dispatch_event(end);
        // With the button up again already, the window would stick to the pointer.
        let held = unsafe { GetAsyncKeyState(button as i32) } < 0;
        // A hidden desktop has no real button, so there a test's word is enough.
        #[cfg(not(feature = "released"))]
        let held = held || desk_control::fake::on();
        if !held {
            return;
        }
        let window = ui.window().with_winit_window(|w| w.window_handle().ok().map(|h| h.as_raw())).flatten();
        let Some(RawWindowHandle::Win32(window)) = window else { return };
        let mut at = POINT::default();
        // SAFETY: our own window, a point of our own, and plain numbers.
        unsafe {
            GetCursorPos(&mut at);
            ReleaseCapture();
            PostMessageW(window.hwnd.get() as _, WM_NCLBUTTONDOWN, HTCAPTION as usize, ((at.y as isize & 0xFFFF) << 16) | (at.x as isize & 0xFFFF));
        }
    });
}

/// Where a panel this big goes for an icon here: above it and centred on it, but always inside the work area.
fn beside((x, y): (i32, i32), [w, h]: [i32; 2], [left, top, right, bottom]: [i32; 4], gap: i32) -> (i32, i32) {
    let inside = |v: i32, from: i32, to: i32| v.min(to).max(from);
    (inside(x - w / 2, left + gap, right - gap - w), inside(y - gap - h, top + gap, bottom - gap - h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_screen_counts_in_its_own_scaling() {
        // 1366 by 768 at 125%, with a taskbar of 48, has less room across than the window's usual least.
        let (wide, tall) = room_on([0, 0, 1366, 708], 1.25);
        assert!((wide - 1092.8).abs() < 0.01 && (tall - 558.4).abs() < 0.01, "{wide} by {tall}");
        assert!(wide < LEAST.0 && tall < LEAST.1);
        // One to the left of the first screen has the same room as anywhere else.
        assert_eq!(room_on([-1920, 0, 0, 1032], 1.0), (1920.0, 1024.0));
    }

    #[test]
    fn a_low_screen_loses_the_looks_before_the_words_shrink() {
        // The private build with the microphones, the dock, the jobs, and one app playing, on a screen 640 tall with a
        // taskbar of 48. An error is 26 more, and Back and Next are 35.
        let whole = 668.0 - 35.0;
        assert_eq!(fit(572.0, whole, 66.0), (1.0, true));
        for more in [26.0, 35.0, 26.0 + 35.0] {
            let (words, low) = fit(572.0, whole + more, 66.0);
            assert!(low && (0.9..1.0).contains(&words) && (whole + more - 66.0) * words <= 572.01, "{more}: {words}");
        }
        assert_eq!(fit(652.0, whole, 66.0), (652.0 / whole, false), "720 tall, with one app");
        assert_eq!(fit(652.0, whole + 35.0, 66.0), (1.0, true), "720 tall, with more");
        assert!(!fit(500.0, 560.0, 0.0).1, "there are no looks to lose");
        let (words, low) = fit(1012.0, whole + 35.0, 66.0);
        assert!(!low && words > 1.5, "1080 tall has room for the largest words");
    }

    #[test]
    fn stays_on_the_screen_and_clear_of_the_taskbar() {
        let (size, below) = ([322, 334], [0, 0, 2560, 1392]);
        assert_eq!(beside((2300, 1416), size, below, 10), (2139, 1048), "over an icon in the taskbar");
        assert_eq!(beside((2550, 1416), size, below, 10), (2228, 1048), "in the corner");
        assert_eq!(beside((2300, 1300), size, below, 10), (2139, 956), "over one under the ^ arrow");
        assert_eq!(beside((2300, 20), size, [0, 48, 2560, 1440], 10), (2139, 58), "with the taskbar at the top");
        assert_eq!(beside((-100, 1416), size, [-1920, 0, 0, 1392], 10), (-332, 1048), "on a second screen to the left");
    }

    #[test]
    fn one_he_moved_only_moves_as_far_as_it_has_to() {
        let (size, work) = ([322, 334], [0, 0, 2560, 1392]);
        assert_eq!(within((400, 300), size, work), (400, 300), "it grew, and still fits");
        assert_eq!(within((400, 1200), size, work), (400, 1058), "it grew past the taskbar");
        assert_eq!(within((-2000, 40), size, [-1920, 0, 0, 1392]), (-1920, 40), "on a second screen to the left");
        assert_eq!(within((400, 300), [322, 1500], work), (400, 0), "taller than the screen");
    }
}
