//! The small panel over the tray icon, and how both windows look to Windows: their icon, title bar, and corners.

use rocker_theme::{Look, Rgb, Tool};
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::winit::platform::windows::{Color, CornerPreference, WindowAttributesExtWindows, WindowExtWindows};
use slint::winit_030::winit::window::{Icon, Theme};
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{ComponentHandle, Image, PhysicalPosition, PhysicalSize, PlatformError, SharedPixelBuffer};
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::{Desk, DeskWindow, Volume};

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
        let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &mut screen);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
    }
    let work = screen.rcWork;
    ([work.left, work.top, work.right, work.bottom], dpi as f32 / 96.0)
}

/// Make this window the panel, and say how tall it may get: what the icon's screen has.
pub fn room(ui: &DeskWindow, icon: (i32, i32)) -> f32 {
    ui.global::<Desk>().set_panel_only(true);
    let ([_, top, _, bottom], scale) = screen(icon);
    (bottom - top) as f32 / scale - 2.0 * GAP
}

/// Make what's in it fit a panel at most this tall, and give the volume what the rest leaves. It counts what's really there,
/// which changes with what's playing and what went wrong, so it's asked again each time that may have changed.
pub fn measure(ui: &DeskWindow, all: f32) {
    let (desk, volume) = (ui.global::<Desk>(), ui.global::<Volume>());
    let normal = |length: f32| length / ui.global::<crate::T>().get_rem() * 14.0;
    // Half a pixel to spare, so a panel that fits exactly is never a rounding away from needing Back and Next.
    let (most, low) = fit(all - 0.5, normal(ui.get_panel_least()), normal(desk.get_panel_looks()));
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

/// Put the panel by the icon, on the icon's own screen and clear of the taskbar, wherever that is.
pub fn place(ui: &DeskWindow, icon: (i32, i32)) {
    let (work, scale) = screen(icon);
    let size = [ui.get_panel_wide(), ui.get_panel_tall()].map(|v| (v * scale).round() as i32);
    let (x, y) = beside(icon, size, work, (GAP * scale) as i32);
    ui.window().set_size(PhysicalSize::new(size[0] as u32, size[1] as u32));
    ui.window().set_position(PhysicalPosition::new(x, y));
}

/// It closes as soon as something else is clicked. The tray hears that it was that, and not Esc, because the click may have
/// been on the icon.
pub fn close_when_left(ui: &DeskWindow) {
    let mut had_it = false;
    let panel = ui.as_weak();
    ui.window().on_winit_window_event(move |_, event| {
        if let WindowEvent::Focused(now) = event {
            if had_it && !now && let Some(p) = panel.upgrade() {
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
}
