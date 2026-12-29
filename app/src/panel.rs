//! The small panel over the tray icon, and how both windows look to Windows: their icon, title bar, and corners.

use rocker_theme::{Look, Rgb, Tool};
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::winit::platform::windows::{Color, CornerPreference, WindowAttributesExtWindows, WindowExtWindows};
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::winit::window::{Icon, Theme};
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{ComponentHandle, Image, PhysicalPosition, PhysicalSize, PlatformError, SharedPixelBuffer};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint, MonitorFromRect};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, ReleaseCapture, VK_LBUTTON, VK_RBUTTON};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::remember::{Kept, Last};
use crate::tools::steady;
use crate::{Desk, DeskWindow, Volume, frame, single};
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
            grow(&ui, was, look.text);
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

/// Bigger words need a bigger window to be bigger in, so it grows by as much as they did, as far as its screen has room, and
/// gets its own size back with the words. One that fills the screen stays as it is until it doesn't.
fn grow(ui: &DeskWindow, was: f32, now: f32) {
    // try_it.rs draws in memory, where there's no screen to stay on.
    let Some(window) = single::ours().filter(|_| !cfg!(feature = "try")) else {
        let least = [ui.get_least_wide(), ui.get_least_tall()].map(|v| (v * ui.window().scale_factor()).round());
        let size = ui.window().size();
        let [w, h] = [(size.width, least[0]), (size.height, least[1])].map(|(v, least)| (v as f32 * now / was).round().max(least) as u32);
        return ui.window().set_size(PhysicalSize::new(w, h));
    };
    if !ui.global::<crate::Wide>().get_on() {
        ui.set_liked(0.0);
    } else if ui.get_liked() == 0.0 {
        ui.set_liked(was);
    }
    wish(ui, window, was);
    soon(ui, 0); // after the toolkit has taken in the new words, because winit makes the window taller then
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
    let (work @ [_, top, _, bottom], scale) = screen(icon);
    if icon == PanelAnchor::DOCK { (PanelAnchor::dock_top(work, scale) - top) as f32 / scale - 8.0 - GAP } else { (bottom - top) as f32 / scale - 2.0 * GAP }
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

/// winit counts Windows' own title bar in the least height, but ours is inside the picture.
const TITLE: f32 = 32.0;

/// Let the window be smaller than its least, for a screen with less room than that, so all of it can be reached.
pub fn allow(ui: &DeskWindow, wide: f32, tall: f32) {
    ui.set_least_wide(LEAST.0.min(wide));
    ui.set_least_tall(LEAST.1.min(tall - TITLE));
}

/// Windows draws nothing in the edge it keeps for resizing, at the sides and below.
const EDGE: f32 = 8.0;

/// What a screen has room for, at its own scaling. The thin line Windows draws at each side needs its room too, or the least
/// width would be a little more than fits.
fn room_on([left, top, right, bottom]: [i32; 4], scale: f32) -> (f32, f32) {
    ((right - left - 2 * line(scale)) as f32 / scale, (bottom - top) as f32 / scale - EDGE)
}

/// How far the edge he can see goes past the picture. Windows says one pixel at 125%, the only
/// scaling it was measured at.
fn line(scale: f32) -> i32 {
    scale.round() as i32
}

/// Where a window goes that's this big and wants to be here: all of it on the screen, and no bigger than there's room for.
/// All of it is what he can see, without the edge Windows keeps for resizing.
fn whole(at: (i32, i32), [w, h]: [i32; 2], work @ [left, top, right, bottom]: [i32; 4]) -> [i32; 4] {
    let size = [w.min(right - left), h.min(bottom - top)];
    let (x, y) = within(at, size, work);
    [x, y, x + size[0], y + size[1]]
}

/// The size and place he gave the window, which its screen may not have had room for. The size is for normal words and no
/// scaling, so it can be given back when he goes back to those. `got` is what came of it: while the window is still there, he
/// hasn't moved or resized it himself.
#[derive(Clone, Copy)]
struct Wish {
    size: [f32; 2],
    at: (i32, i32),
    got: [i32; 4],
    /// Which edges of the screen he put it past, and the scaling and words together then.
    past: [bool; 4],
    k: f32,
}

fn past([x, y, x2, y2]: [i32; 4], [left, top, right, bottom]: [i32; 4]) -> [bool; 4] {
    [x < left, y < top, x2 > right, y2 > bottom]
}

#[derive(Default)]
struct Fitting {
    wish: std::cell::Cell<Option<Wish>>,
    /// The words, the scaling, the least size, or its room changed, and the window hasn't been given its new size yet.
    due: std::cell::Cell<bool>,
    away: std::cell::Cell<bool>,
    /// Its screen and the room there, the last time the window wasn't away.
    room: std::cell::Cell<(isize, [i32; 4])>,
    /// It changed while he was dragging it, to a screen with other scaling for one.
    held: std::cell::Cell<bool>,
    /// And then he gave it another size himself.
    sized: std::cell::Cell<bool>,
    /// Where it was snapped before the scaling, the words, or the least size changed.
    snapped: std::cell::Cell<Option<[i32; 4]>>,
    /// Where it was when Windows last said it's full size.
    zoomed: std::cell::Cell<Option<[i32; 4]>>,
    /// It was full size the last time, and this is where it goes when it isn't.
    under: std::cell::Cell<Option<[i32; 4]>>,
    soon: std::cell::Cell<bool>,
    /// When it came back from full size, minimised, or snapped, and had to be given its size again because of that.
    back: std::cell::Cell<Option<std::time::Instant>>,
    /// Where the window was when it was given its size again just after it came back, and when it came back.
    before: std::cell::Cell<Option<([i32; 4], std::time::Instant)>>,
    /// It fell back to this, so it's about to get its size a second time, if it's still there then. There's no third.
    again: std::cell::Cell<Option<[i32; 4]>>,
}

thread_local!(static FITTING: Fitting = Fitting::default());

/// Minimised, full size, or snapped. Windows looks after its place, and gives the old one back later. On the way out of full
/// size, Windows says that it isn't any more a moment before it's back in its place, so one that hasn't moved since counts.
fn away(window: HWND) -> bool {
    let all = Some(edges(window).0);
    // SAFETY: each only asks about a window.
    let (small, zoomed, snapped) = unsafe { (IsIconic(window) != 0, IsZoomed(window) != 0, IsWindowArranged(window) != 0) };
    small || snapped || FITTING.with(|f| {
        // Once it's anywhere else, a normal window he puts in that same place is just a normal window.
        if zoomed || f.zoomed.get() != all {
            f.zoomed.set(all.filter(|_| zoomed));
        }
        f.zoomed.get() == all
    })
}

/// The room on the screen that the middle of this is on.
fn work_of([left, top, right, bottom]: [i32; 4]) -> [i32; 4] {
    screen(((left + right) / 2, (top + bottom) / 2)).0
}

/// The same, and which screen that is.
fn room_of(all @ [left, top, right, bottom]: [i32; 4]) -> (isize, [i32; 4]) {
    // SAFETY: it takes any place.
    let on = unsafe { MonitorFromPoint(POINT { x: (left + right) / 2, y: (top + bottom) / 2 }, MONITOR_DEFAULTTONEAREST) };
    (on as isize, work_of(all))
}

fn being_dragged(window: HWND) -> bool {
    let mut now = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    // SAFETY: a record of our own, with its size in it.
    unsafe { GetGUIThreadInfo(GetWindowThreadProcessId(window, std::ptr::null_mut()), &mut now) != 0 && now.flags & GUI_INMOVESIZE != 0 }
}

/// The whole window with its invisible edge, and the picture inside it, both on the screen.
pub fn edges(window: HWND) -> ([i32; 4], [i32; 4]) {
    let (mut all, mut inner, mut at) = (RECT::default(), RECT::default(), POINT::default());
    // SAFETY: records of our own.
    unsafe {
        GetWindowRect(window, &mut all);
        GetClientRect(window, &mut inner);
        ClientToScreen(window, &mut at);
    }
    ([all.left, all.top, all.right, all.bottom], [at.x, at.y, at.x + inner.right, at.y + inner.bottom])
}

/// The same for one that's away: what it goes back to.
fn normal(window: HWND, scale: f32) -> ([i32; 4], [i32; 4]) {
    let (r, edge) = (placement(window).rcNormalPosition, resize_edge(scale));
    let (x, y) = bar_before([r.left, r.top, r.right, r.bottom]);
    let [left, top, right, bottom] = [r.left + x, r.top + y, r.right + x, r.bottom + y];
    ([left, top, right, bottom], [left + edge, top, right - edge, bottom - edge])
}

fn placement(window: HWND) -> WINDOWPLACEMENT {
    let mut place = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    // SAFETY: a record of our own, with its size in it.
    unsafe { GetWindowPlacement(window, &mut place) };
    place
}

/// How much of its screen a taskbar at the left or top takes. Windows counts the place a window goes back to from after that.
fn bar_before([left, top, right, bottom]: [i32; 4]) -> (i32, i32) {
    let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: records of our own, one with its size in it.
    unsafe { GetMonitorInfoW(MonitorFromRect(&RECT { left, top, right, bottom }, MONITOR_DEFAULTTONEAREST), &mut screen) };
    (screen.rcWork.left - screen.rcMonitor.left, screen.rcWork.top - screen.rcMonitor.top)
}

/// The size and place he gave it, or for one that's `away`, the ones it goes back to.
fn asked(ui: &DeskWindow, window: HWND, text: f32, away: bool) -> Wish {
    let scale = ui.window().scale_factor();
    let line = line(scale);
    let (all, [left, top, right, bottom]) = if away { normal(window, scale) } else { edges(window) };
    let (mut size, mut at) = ([right - left, bottom - top].map(|v| v as f32 / (scale * text)), (left - line, top));
    let (old, due, room) = FITTING.with(|f| (f.wish.get(), f.due.get(), f.room.get().1));
    let (mut past, mut k) = (past([left - line, top, right + line, bottom + line], room), scale * text);
    // SAFETY: it only asks about a window. A snapped one is as big as it is, whatever it's still waiting for.
    if let Some(old) = old.filter(|_| away || unsafe { IsWindowArranged(window) == 0 }) {
        let got = old.got;
        // While it's still waiting for the last change, the window isn't what he asked for.
        if due || (got[2] - got[0], got[3] - got[1]) == (all[2] - all[0], all[3] - all[1]) {
            size = old.size;
        }
        if due || (got[0], got[1]) == (all[0], all[1]) {
            at = old.at;
        }
        if due || got == all {
            (past, k) = (old.past, old.k);
        }
    }
    Wish { size, at, got: all, past, k }
}

/// Note those before the words, the scaling, the least size, or its room change them.
fn wish(ui: &DeskWindow, window: HWND, text: f32) {
    FITTING.with(|f| {
        if f.again.take().is_some_and(|was| was != edges(window).0) {
            f.due.set(false); // it's been put somewhere else since, so that's what he wants now
        }
    });
    let wish = asked(ui, window, text, away(window));
    FITTING.with(|f| {
        // SAFETY: each only asks about a window.
        if unsafe { IsWindowArranged(window) != 0 && IsIconic(window) == 0 } {
            f.snapped.set(f.snapped.get().or(Some(edges(window).0)));
        }
        if !f.due.replace(true) {
            f.wish.set(Some(wish));
            f.sized.set(false);
        }
    });
}

/// Give the window its size again and put all of it on its screen, after a change that wasn't his. One he's holding gets only its
/// size, once he lets go, and stays where he put it.
fn settle(ui: &DeskWindow) {
    let Some(window) = single::ours().filter(|_| FITTING.with(|f| f.due.get())) else { return };
    // SAFETY: our own window, and plain numbers.
    let put = |[left, top, right, bottom]: [i32; 4]| unsafe {
        SetWindowPos(window, std::ptr::null_mut(), left, top, right - left, bottom - top, SWP_NOZORDER | SWP_NOACTIVATE);
    };
    let (scale, (all, picture)) = (ui.window().scale_factor(), edges(window));
    if away(window) {
        // New scaling leaves it as many pixels as before, but winit goes by the size and the title bar Windows would give it.
        let (work @ [left, top, right, bottom], edge) = (work_of(all), resize_edge(scale));
        // SAFETY: each only asks about a window.
        let (zoomed, small) = unsafe { (IsZoomed(window) != 0, IsIconic(window) != 0) };
        let snapped = if small { None } else { FITTING.with(|f| f.snapped.take()) };
        let was = if zoomed { Some([left - edge, top - edge, right + edge, bottom + edge]) } else { snapped.filter(|&was| work_of(was) == work) };
        if let Some(was) = was.filter(|&was| was != all) {
            put(was);
        }
        return;
    }
    if being_dragged(window) {
        return soon(ui, 100);
    }
    FITTING.with(|f| {
        f.due.set(false);
        f.snapped.set(None); // it isn't snapped any more
        let (text, held, line) = (ui.global::<crate::T>().get_text(), f.held.take(), line(scale));
        let (again, back) = (f.again.take(), f.back.take().or(f.away.get().then(std::time::Instant::now)));
        if held && f.sized.get() {
            return f.wish.set(None); // he resized it since the change, so it's as he wants it
        }
        if again.is_some_and(|was| was != all) {
            return; // it's been put somewhere else since it fell back
        }
        let Some(mut wish) = f.wish.get() else { return };
        let seen = [picture[0] - line, all[1], picture[2] + line, picture[3] + line];
        let size = [0, 1].map(|n| (wish.size[n] * scale * text).round() as i32 + [2 * line, line][n]);
        let there = |(x, y): (i32, i32)| work_of([x, y, x + size[0], y + size[1]]);
        let work = work_of(seen);
        let at = if !held && there(wish.at) == work { wish.at } else { (seen[0], seen[1]) };
        let full = |to: [i32; 4]| [0, 1, 2, 3].map(|n| to[n] + all[n] - seen[n]);
        let mut to = whole(at, size, work);
        if wish.k == scale * text && at == wish.at {
            // Only the taskbar changed, so an edge he'd put past the screen stays there.
            let his = [at.0, at.1, at.0 + size[0], at.1 + size[1]];
            let room = [0, 1, 2, 3].map(|n| if !wish.past[n] { work[n] } else if n < 2 { work[n].min(his[n]) } else { work[n].max(his[n]) });
            to = Some(whole(at, size, room)).filter(|&to| reachable(full(to), scale)).unwrap_or(to);
        }
        if held {
            to = [at.0, at.1, at.0 + to[2] - to[0], at.1 + to[3] - to[1]];
            (wish.at, wish.past, wish.k) = (at, past(to, work), scale * text);
        }
        if to != seen {
            // In one step, so it's never seen halfway. Slint's own set_size would add the title bar Windows no longer draws.
            put(full(to));
            f.before.set(back.filter(|at| again.is_none() && at.elapsed() < LATE).map(|at| (all, at)));
        }
        f.wish.set(Some(Wish { got: edges(window).0, ..wish }));
    });
}

/// Settle once what's going on now is over.
fn soon(ui: &DeskWindow, wait: u64) {
    if FITTING.with(|f| f.soon.replace(true)) {
        return;
    }
    let ui = ui.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_millis(wait), move || {
        FITTING.with(|f| f.soon.set(false));
        if let Some(ui) = ui.upgrade() {
            settle(&ui);
        }
    });
}

/// Whether he can get hold of the title bar, so he can move the window himself. Its three buttons don't count.
pub fn reachable(all: [i32; 4], scale: f32) -> bool {
    let ([left, top, right, bottom], some) = (work_of([all[0], all[1], all[2], all[1]]), (TITLE * scale / 2.0) as i32);
    let (edge, buttons) = (resize_edge(scale), (3.0 * frame::BUTTON as f32 * scale) as i32);
    all[2] - edge - buttons - left >= some && right - all[0] - edge >= some && all[1] + some >= top && bottom - all[1] >= some
}

/// The window's least size goes with the screen it's on, so one that's moved to a smaller screen can be made to fit there.
///
/// Decision (29 December 2026): Rocker moves the window only when something other than him changed the room it has: the scaling,
/// the words, its screen, or the taskbar. It never does because of where he put it, so one he left partly off the screen comes
/// back there after it was minimised or full size, unless its screen has changed or none of its title bar can be reached. When
/// only the taskbar changes, an edge that was past the screen already stays past it.
pub fn keep_to_screen(ui: &DeskWindow, event: &WindowEvent) {
    if matches!(event, WindowEvent::Moved(_) | WindowEvent::Resized(_)) && fell_back() {
        soon(ui, 0);
    }
    match event {
        WindowEvent::Moved(_) => check(ui, None),
        WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
            check(ui, Some(*scale_factor as f32));
            room_changed(ui);
        }
        _ => {}
    }
    match event {
        WindowEvent::Moved(_) | WindowEvent::Resized(_) => changed(),
        WindowEvent::CloseRequested => {
            crate::single::unmark();
            save();
        }
        _ => {}
    }
}

/// Look again in a second. The taskbar takes its new height a moment after new scaling, and Explorer lets go of its room and
/// takes it back when it starts again.
pub fn room_changed(ui: &DeskWindow) {
    let ui = ui.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_secs(1), move || {
        if let Some(ui) = ui.upgrade() {
            check(&ui, None);
        }
    });
}

/// How long after a window came back the end of its restore can still come.
const LATE: std::time::Duration = std::time::Duration::from_secs(5);

/// Whether Windows has put the window back to how it was just before it was given its size again.
///
/// Decision (29 December 2026): on a busy PC, a restore can still be going on after the window has its new size, and it ends by
/// putting the old one back. That was taken for the size he wanted, so the next new scaling left him with a window two thirds of
/// its size. It's given its size once more, and only once, so it never fights with anything. Only a window that has just come
/// back is looked at, because a program that puts windows in zones may put one in the same place twice, and that's his place.
fn fell_back() -> bool {
    let Some(window) = single::ours() else { return false };
    FITTING.with(|f| {
        let now = edges(window).0;
        if f.again.get().is_some_and(|was| was != now) && !away(window) {
            f.again.set(None); // somewhere else, before it got its size again
            f.due.set(false);
        }
        let Some((was, at)) = f.before.get() else { return false };
        if at.elapsed() > LATE || being_dragged(window) {
            f.before.set(None);
        } else if !f.due.get() && !away(window) && f.wish.get().is_none_or(|wish| wish.got != now) {
            // Either way it's over. Anywhere but its old place, he or another program has put it there.
            f.before.set(None);
            if now == was {
                f.again.set(Some(was));
                f.due.set(true);
                return true;
            }
        }
        false
    })
}

/// He's resizing it.
pub fn sizing() {
    FITTING.with(|f| f.sized.set(true));
}

fn check(ui: &DeskWindow, scale: Option<f32>) {
    let Some(window) = single::ours() else { return };
    let (text, now, gone) = (ui.global::<crate::T>().get_text(), ui.window().scale_factor(), away(window));
    let all = if gone { normal(window, now) } else { edges(window) }.0;
    let (on, work) = room_of(all);
    let (was_gone, (was_on, was)) = FITTING.with(|f| (f.away.replace(gone), f.room.get()));
    // One that comes back can have lost its screen. One he moves to another screen hasn't.
    let other = !gone && work != was && (was_gone || on == was_on);
    if scale.is_some() || other || !gone && was_gone && !reachable(all, now) {
        wish(ui, window, text);
    }
    if !gone {
        FITTING.with(|f| f.room.set((on, work)));
    }
    if !gone {
        let (wide, tall) = room_on(work, scale.unwrap_or(now));
        let least = (LEAST.0.min(wide), LEAST.1.min(tall - TITLE));
        if least != (ui.get_least_wide(), ui.get_least_tall()) {
            wish(ui, window, text); // winit makes the window taller each time its least size changes
            allow(ui, wide, tall);
        }
    }
    if FITTING.with(|f| f.due.get()) {
        if was_gone && !gone {
            FITTING.with(|f| f.back.set(Some(std::time::Instant::now())));
        }
        FITTING.with(|f| f.held.set(f.held.get() || being_dragged(window)));
        soon(ui, 0);
    }
}

/// The window's size, its place, and its page, for the next time.
struct Keep {
    ui: slint::Weak<DeskWindow>,
    home: std::path::PathBuf,
    log: desk_tools::Log,
    timer: slint::Timer,
    /// How the window was when it was last looked at, and what the file says.
    seen: Option<Last>,
    file: Kept,
    /// The last one while it wasn't minimised and he wasn't dragging it.
    still: Option<Last>,
}

thread_local!(static KEEP: std::cell::RefCell<Option<Keep>> = const { std::cell::RefCell::new(None) });

/// Open the window as it was the last time, and keep how it is from now on.
pub fn remember(ui: &DeskWindow, home: &std::path::Path, log: desk_tools::Log) {
    let file = Kept::read(home);
    let seen = Some(first_size(ui, file.place));
    KEEP.set(Some(Keep { ui: ui.as_weak(), home: home.into(), log, timer: Default::default(), seen, file, still: seen }));
}

/// Something about it changed, so write it down once it's been the same for a second.
pub fn changed() {
    KEEP.with_borrow_mut(|keep| {
        let Some(keep) = keep else { return };
        keep.still = keep.ui.upgrade().and_then(|ui| for_next_time(&ui, keep.still));
        keep.timer.start(slint::TimerMode::SingleShot, std::time::Duration::from_secs(1), || {
            if single::ours().is_some_and(being_dragged) { changed() } else { save() }
        });
    });
}

/// Write it down now, because he closes it or Windows is shutting down.
pub fn save() {
    if let Some(ui) = KEEP.with_borrow(|keep| keep.as_ref()?.ui.upgrade()) {
        settle(&ui); // one he let go of a moment ago can still be waiting for its size
    }
    KEEP.with_borrow_mut(|keep| {
        let Some(keep) = keep else { return };
        let Some(ui) = keep.ui.upgrade() else { return };
        let Some(now) = for_next_time(&ui, keep.still) else { return };
        // One he hasn't moved or resized yet has nothing to say about its place, only about its page.
        let place = if keep.seen.replace(now) == Some(now) { keep.file.place } else { Some(now) };
        let kept = Kept { place, page: Some(crate::page_name(&ui).into()) };
        if kept == keep.file {
            return;
        }
        match kept.save(&keep.home) {
            Ok(()) => keep.file = kept,
            Err(e) => {
                (keep.log)(&format!("FAILED window.txt: {e}"));
                keep.seen = None; // so it's tried again the next time
            }
        }
    });
}

/// The size and place he gave it, and the room it had there. While he drags it, and when it's minimised, it's how it was before that.
///
/// Decision: Windows doesn't call it snapped after it reopens. The snapped picture is then his own size, even when he goes
/// back to Normal words. Taking the size underneath would make it jump on the next change of words, scaling, or taskbar.
fn for_next_time(ui: &DeskWindow, still: Option<Last>) -> Option<Last> {
    let window = single::ours()?;
    let (scale, text) = (ui.window().scale_factor(), ui.global::<crate::T>().get_text());
    // SAFETY: each only asks about a window.
    let (small, snapped, zoomed) = unsafe { (IsIconic(window) != 0, IsWindowArranged(window) != 0, IsZoomed(window) != 0) };
    let full = zoomed || small && placement(window).flags & WPF_RESTORETOMAXIMIZED != 0;
    if being_dragged(window) || small && !full {
        return still;
    }
    // The size under a full window hasn't taken in the new words yet. Keep its old scale with it until it does.
    if full && FITTING.with(|f| f.due.get()) {
        return still.map(|last| Last { full, ..last });
    }
    let Wish { size, got, .. } = asked(ui, window, text, !snapped && away(window));
    Some(recorded(size, got, full, work_of(got), scale, text))
}

fn recorded(size: [f32; 2], [x, y, right, bottom]: [i32; 4], full: bool, room: [i32; 4], scale: f32, text: f32) -> Last {
    let edge = resize_edge(scale);
    let pixels = Some([right - x - 2 * edge, bottom - y - edge]);
    Last { size, pixels, at: (x + edge - line(scale), y), full, room, scale: scale * text }
}

/// Make it full size when it was the last time, once it has its own title bar. It covered the screen already, so nothing jumps.
pub fn full_again(window: HWND) {
    let Some([left, top, right, bottom]) = FITTING.with(|f| f.under.take()) else { return };
    let (x, y) = bar_before([left, top, right, bottom]);
    let mut place = placement(window);
    (place.flags, place.showCmd) = (0, SW_SHOWMAXIMIZED as u32);
    place.rcNormalPosition = RECT { left: left - x, top: top - y, right: right - x, bottom: bottom - y };
    // SAFETY: our own window, and a record of our own.
    unsafe { SetWindowPlacement(window, &place) };
}

/// The edge Windows keeps for resizing, with the line he can see in it.
fn resize_edge(scale: f32) -> i32 {
    let dpi = (scale * 96.0).round() as u32;
    // SAFETY: plain numbers.
    unsafe { GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) }
}

/// The window opens as it was the last time. If its screen's room, the scaling, or the words changed since, or none of its title
/// bar can be reached, all of it goes on the screen. The first time, and when its screen has gone, it opens at the size it likes
/// best in the middle of the main screen, or as big as the screen when there isn't room for that. Then the list down the side
/// shows icons if it has to.
///
/// Windows' own place for a new window is a step down and right of the last one, and at 125% on a laptop that put the close
/// button off the screen in about half of the openings. It's said here because after this the window shows before anything of
/// ours runs again.
fn first_size(ui: &DeskWindow, last: Option<Last>) -> Last {
    let middle = |[left, top, right, bottom]: [i32; 4]| ((left + right) / 2, (top + bottom) / 2);
    // SAFETY: it takes any place.
    let there = |(x, y)| !unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL) }.is_null();
    let last = last.filter(|l| there(middle(l.room)));
    let (work @ [left, top, right, bottom], scale) = screen(last.map_or((0, 0), |l| middle(l.room)));
    let (room, text) = (room_on(work, scale), ui.global::<crate::T>().get_text());
    let k = scale * text;
    let (line, edge) = (line(scale), resize_edge(scale));
    allow(ui, room.0, room.1);
    let least = [ui.get_least_wide(), ui.get_least_tall()];
    // The work area can stay the same when another screen goes away. Windows' drag limit covers all the
    // screens still there and includes the invisible frame. The saved pixels are just the picture.
    // SAFETY: all four metrics describe the desktop in pixels.
    let limit = unsafe {
        picture_limit([GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN)],
                      [GetSystemMetrics(SM_CXMAXTRACK), GetSystemMetrics(SM_CYMAXTRACK)], edge)
    };
    let (mut set, got) = first_place(last, work, limit, scale, text, least, |all| reachable(all, scale));
    let mut at = (got[0], got[1]);
    let now = recorded(preferred(last), got, last.is_some_and(|l| l.full), work_of(got), scale, text);
    FITTING.with(|f| {
        let past = past([now.at.0, now.at.1, got[2] - edge + line, got[3] - edge + line], work);
        f.wish.set(Some(Wish { size: now.size, at: now.at, got, past, k }));
        f.under.set(now.full.then_some(got));
        f.room.set(room_of(got));
    });
    if now.full {
        // As big as the screen until it's full size.
        let size = [right - left, bottom - top];
        let (cut, middle) = opening(size, None, work, line, edge);
        (set, at) = (cut.or(Some(size)), middle);
    }
    if let Some([w, h]) = set {
        ui.window().set_size(PhysicalSize::new(w as u32, h as u32));
    }
    ui.window().set_position(PhysicalPosition::new(at.0, at.1));
    now
}

fn preferred(last: Option<Last>) -> [f32; 2] {
    last.map_or([1416.0, 640.0], |l| l.size)
}

/// On a screen with higher scaling the edge can grow while the drag limit stays the same. A picture that fits
/// the desktop still fits there, even when the invisible frame takes it a few pixels past that limit.
fn picture_limit(desktop: [i32; 2], track: [i32; 2], edge: i32) -> [i32; 2] {
    [desktop[0].max(track[0] - 2 * edge), desktop[1].max(track[1] - edge)]
}

/// Decision: only the picture Windows gave it says how far he left it past an edge. The size he wanted can be bigger
/// because Rocker fitted it. Without the picture, keep his place only when the size itself fits.
fn first_place(last: Option<Last>, work @ [left, top, right, bottom]: [i32; 4], limit: [i32; 2], scale: f32, text: f32,
               least: [f32; 2], can_reach: impl Fn([i32; 4]) -> bool) -> (Option<[i32; 2]>, [i32; 4]) {
    let (line, edge) = (line(scale), resize_edge(scale));
    let likes = preferred(last);
    let size = [0, 1].map(|n| ((likes[n] * text).max(least[n]) * scale).round() as i32);
    let all = |[w, h]: [i32; 2], (x, y): (i32, i32)| [x, y, x + w + 2 * edge, y + h + edge];
    if let Some(l) = last.filter(|l| (l.room, l.scale) == (work, scale * text)) {
        let saved = l.pixels.unwrap_or(size);
        let pixels = [0, 1].map(|n| saved[n].max((least[n] * scale).round() as i32));
        let room = [right - left - 2 * line, bottom - top - line];
        // A window spanning screens must still be a size he could give it. A deliberate move doesn't change its size.
        let plausible = [0, 1].into_iter().all(|n| {
            saved[n] >= 200 && (pixels[n] <= room[n] || l.pixels.is_some() && pixels[n] == size[n] && pixels[n] <= limit[n])
        });
        let got = all(pixels, (l.at.0 + line - edge, l.at.1));
        if plausible && can_reach(got) {
            return (Some(pixels), got);
        }
    }
    let (cut, at) = opening(size, last.map(|l| l.at), work, line, edge);
    (cut.or(last.map(|_| size)), all(cut.unwrap_or(size), at))
}

/// The picture's size if it can't have the one it likes, and where the window goes, counted from its invisible edge. `at` is
/// where he'd see it, and without that it's in the middle.
fn opening([w, h]: [i32; 2], at: Option<(i32, i32)>, work @ [left, top, right, bottom]: [i32; 4], line: i32, edge: i32) -> (Option<[i32; 2]>, (i32, i32)) {
    let all = [w + 2 * line, h + line];
    let [x, y, x2, y2] = whole(at.unwrap_or(((left + right - all[0]) / 2, (top + bottom - all[1]) / 2)), all, work);
    let size = [x2 - x - 2 * line, y2 - y - line];
    ((size != [w, h]).then_some(size), (x + line - edge, y))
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
        PanelAnchor::above_dock(work, scale, size, PanelAnchor::dock_top(work, scale))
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
//
// Decision (28 December 2026): only a real double-click is one. It went by Windows' own limit, half a second, so Settings
// opened and then pressed again to shut it did nothing.
const PAIR: std::time::Duration = std::time::Duration::from_millis(200);

#[derive(Default)]
pub(crate) struct Clicks {
    pointer: Option<(i32, i32)>,
    last: Option<(std::time::Instant, (i32, i32), [bool; 4])>,
    skip_up: bool,
}

impl Clicks {
    fn down(&mut self, at: (i32, i32), layers: [bool; 4], now: std::time::Instant) -> bool {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
        let limit = PAIR.min(std::time::Duration::from_millis(unsafe { GetDoubleClickTime() } as u64));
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
                    let layers = [d.get_panel() == "setup", d.get_panel_only() && (d.get_panel_more() || ui.global::<crate::Mic>().get_expanded()),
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

/// Nothing on the screen changes between the button going down and coming up again (tools/join/steady.rs).
pub(crate) fn note_press(event: &WindowEvent) {
    use slint::winit_030::winit::event::{ElementState, MouseButton, TouchPhase};
    match event {
        WindowEvent::MouseInput { button: MouseButton::Left, state, .. } => steady::pressed(*state == ElementState::Pressed),
        WindowEvent::Touch(touch) if touch.phase == TouchPhase::Started => steady::pressed(true),
        WindowEvent::Touch(touch) if touch.phase != TouchPhase::Moved => steady::pressed(false),
        WindowEvent::Focused(false) => steady::pressed(false),
        _ => {}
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
        // Two presses he meant, one to open it and one to shut it.
        let mut clicks = Clicks::default();
        assert!(!clicks.down((24, 25), [false; 4], now));
        assert!(!clicks.down((24, 25), opened, now + Duration::from_millis(250)));
        assert!(!clicks.skip_up);
    }
}

/// Close the small panel. First it says that it has been up, so the tray never takes it for one that's still opening once it
/// has gone. It's looked at every quarter of a second to say that, so one he closed sooner never said it, and the tray dropped
/// every press until this program had ended.
pub fn put_away(ui: &DeskWindow) {
    crate::tray::panel_shown();
    let _ = ui.hide();
}

thread_local! {
    /// The panel goes once it has read the keys he pressed before that. With whether it's because something else has the keyboard.
    static GOING: std::cell::RefCell<Option<(slint::Weak<DeskWindow>, bool)>> = const { std::cell::RefCell::new(None) };
}

/// A key he pressed is still waiting for the panel.
fn keys_waiting(window: HWND) -> bool {
    let mut next = MSG::default();
    // SAFETY: Windows writes one MSG and leaves it in the queue. WM_QUIT passes any filter.
    unsafe { PeekMessageW(&mut next, window, WM_KEYDOWN, WM_KEYDOWN, PM_NOREMOVE | PM_QS_INPUT | PM_QS_POSTMESSAGE) != 0 && next.message == WM_KEYDOWN }
}

/// Close the panel once it has read the keys that are waiting for it. False when there are none, and then nothing is done.
///
/// Decision (29 December 2026): Windows hands a program what another one sends it before the keys he pressed. So a panel that's held
/// up hears that it lost the keyboard, or that it has to close, before the Esc he pressed first. If that Esc closes it, the tray has
/// to know when he pressed it, to tell a press on the icon after it from the one that closed the panel. Only the keys themselves say
/// whether it does: another can come first, and with something open in the panel it takes two.
fn after_the_keys(ui: &DeskWindow, left: bool) -> bool {
    let Some(window) = single::ours().filter(|&w| keys_waiting(w)) else { return false };
    // Windows only hands out a timer when there's nothing else for the window, not even a key.
    // SAFETY: the timer is the window's own, under a number no other timer of it has.
    let set = unsafe { SetTimer(window, AWAY, 0, Some(keys_read)) } != 0;
    if set {
        GOING.with_borrow_mut(|going| if going.is_none() { *going = Some((ui.as_weak(), left)) });
    }
    set
}

const AWAY: usize = 0x4177_6179;

unsafe extern "system" fn keys_read(window: HWND, _: u32, id: usize, _: u32) {
    // SAFETY: it's the window's own timer.
    unsafe { KillTimer(window, id) };
    let Some((panel, left)) = GOING.take() else { return };
    // An Esc has closed it by now, or none did.
    let _ = panel.upgrade_in_event_loop(move |p| if p.window().is_visible() {
        if left { crate::tray::ask("left"); }
        put_away(&p);
    });
}

/// A click elsewhere closes the panel.
pub fn close_when_left(ui: &DeskWindow) {
    let mut had_it = false;
    let panel = ui.as_weak();
    let mut clicks = Clicks::default();
    ui.window().on_winit_window_event(move |_, event| {
        if let Some(p) = panel.upgrade() && clicks.repeat(&p, event) { return EventResult::PreventDefault; }
        note_press(event);
        if let WindowEvent::Focused(now) = event {
            if had_it && !now && let Some(p) = panel.upgrade() {
                // Explorer can take focus while switching bars. That isn’t a click away.
                if p.global::<Desk>().get_dock_busy() { return EventResult::Propagate; }
                // It also loses the keyboard after Esc, when it's gone already.
                if p.window().is_visible() {
                    // The toolkit doesn't hear of it, so the keys go where they would have gone.
                    if after_the_keys(&p, true) { return EventResult::PreventDefault; }
                    crate::tray::ask("left");
                }
                put_away(&p);
            }
            had_it |= now;
        }
        if matches!(event, WindowEvent::CloseRequested) {
            if panel.upgrade().is_some_and(|p| p.window().is_visible() && after_the_keys(&p, false)) { return EventResult::PreventDefault; }
            crate::tray::panel_shown();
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
        assert!((wide - 1091.2).abs() < 0.01 && (tall - 558.4).abs() < 0.01, "{wide} by {tall}");
        assert!(wide < LEAST.0 && tall < LEAST.1);
        // One to the left of the first screen has the same room as anywhere else.
        assert_eq!(room_on([-1920, 0, 0, 1032], 1.0), (1918.0, 1024.0));
        // At its least width, with its lines, it still fits.
        for (right, scale) in [(1366, 1.25), (1366, 1.5), (1920, 1.75), (1280, 1.0)] {
            let least = LEAST.0.min(room_on([0, 0, right, 708], scale).0);
            assert!((least * scale).round() as i32 + 2 * line(scale) <= right, "{right} at {scale}");
        }
    }

    /// A 1920 by 1200 screen with the taskbar on each edge, at each scaling, and screens to the left of and above the first.
    fn works() -> Vec<([i32; 4], f32)> {
        let mut all = vec![];
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let bar = (48.0 * scale) as i32;
            for (x, y) in [(0, 0), (-1920, 0), (0, -1200), (1920, 300)] {
                for [l, t, r, b] in [[0, 0, 0, bar], [0, bar, 0, 0], [bar, 0, 0, 0], [0, 0, bar, 0]] {
                    all.push(([x + l, y + t, x + 1920 - r, y + 1200 - b], scale));
                }
            }
        }
        all
    }

    fn inside([x, y, x2, y2]: [i32; 4], [left, top, right, bottom]: [i32; 4]) -> bool {
        x >= left && y >= top && x2 <= right && y2 <= bottom && x2 > x && y2 > y
    }

    const LARGEST: f32 = 18.0 / 14.0;
    const DESKTOP: [i32; 2] = [1920, 1080];
    const FITTED: Last = Last {
        size: [1600.0, 850.0], pixels: Some([1918, 1031]), at: (0, 0), full: false, room: [0, 0, 1920, 1032], scale: LARGEST,
    };

    /// The visible rectangle on the screen in the report, with a title bar he can reach.
    fn reopened(last: Last, text: f32) -> [i32; 4] {
        let (size, [x, y, right, bottom]) = first_place(Some(last), FITTED.room, DESKTOP, 1.0, text, [LEAST.0, LEAST.1], |_| true);
        let edge = resize_edge(1.0);
        assert_eq!(size, Some([right - x - 2 * edge, bottom - y - edge]));
        [x + edge - 1, y, right - edge + 1, bottom - edge + 1]
    }

    #[test]
    fn a_window_fitted_for_largest_opens_whole_even_under_a_full_one() {
        for full in [true, false] {
            for pixels in [FITTED.pixels, None] {
                assert_eq!(reopened(Last { full, pixels, ..FITTED }, LARGEST), FITTED.room);
            }
        }
    }

    #[test]
    fn moving_the_fitted_window_keeps_both_its_place_and_its_actual_size() {
        let moved = Last { at: (-180, 70), ..FITTED };
        assert_eq!(reopened(moved, LARGEST), [-180, 70, 1740, 1102]);
        let widest = Last { size: DESKTOP.map(|n| n as f32 / LARGEST), pixels: Some(DESKTOP), ..moved };
        assert_eq!(reopened(widest, LARGEST), [-180, 70, 1742, 1151]);
        // Larger than the entire remaining desktop, even though he could reach the title bar.
        assert_eq!(reopened(Last { pixels: Some([2057, 1093]), ..moved }, LARGEST), FITTED.room);
        let old = Last { pixels: None, scale: 1.0, ..moved };
        assert_eq!(reopened(old, 1.0), [-180, 70, 1422, 921]);
    }

    #[test]
    fn raising_the_least_size_keeps_the_place_he_chose() {
        let least = [LEAST.0, LEAST.1];
        for scale in [1.25, 1.5] {
            let minimum = least.map(|n| (n * scale).round() as i32);
            for short in [[1, 0], [0, 1], [1, 1], [40, 15]] {
                let pixels = Some([0, 1].map(|n| minimum[n] - short[n]));
                let last = Last { size: least, pixels, at: (-150, 60), scale, ..FITTED };
                let (set, got) = first_place(Some(last), last.room, DESKTOP, scale, 1.0, least, |_| true);
                assert_eq!(set, Some(minimum));
                assert_eq!((got[0] + resize_edge(scale) - line(scale), got[1]), last.at);
            }
        }
    }

    #[test]
    fn a_window_can_span_equal_and_unequal_screens() {
        // The middle of each window is on the screen whose work area was saved.
        for (room, desktop, pixels, at) in [
            ([2560, 0, 5120, 1392], [5120, 1440], [5118, 950], (0, 0)),
            ([-1280, 0, 0, 976], [5120, 2160], [3400, 900], (-1800, 0)),
            ([0, 0, 1920, 1032], [1920, 2160], [1600, 2159], (0, -1080)),
        ] {
            let last = Last { room, size: pixels.map(|v| v as f32), pixels: Some(pixels), at, scale: 1.0, ..FITTED };
            let (set, got) = first_place(Some(last), room, desktop, 1.0, 1.0, [LEAST.0, LEAST.1], |_| true);
            assert_eq!(set, Some(pixels));
            assert_eq!((got[0] + resize_edge(1.0) - 1, got[1]), at);
        }
    }

    #[test]
    fn the_drag_limit_includes_the_frame_but_doesnt_cost_a_screen_at_higher_scaling() {
        assert_eq!(picture_limit([2560, 1440], [2580, 1460], 8), [2564, 1452]);
        assert_eq!(picture_limit([5120, 1440], [5140, 1460], 13), [5120, 1447]);
    }

    #[test]
    fn a_span_is_fitted_when_the_other_screen_is_gone() {
        let room = [0, 0, 2560, 1392];
        let edge = resize_edge(1.0);
        let limit = picture_limit([2560, 1440], [2580, 1460], edge);
        for (pixels, at, fitted) in [
            ([4608, 700], (0, 40), [2558, 700]),
            ([4352, 700], (200, 40), [2558, 700]),
            ([1600, 2500], (60, 40), [1600, 1391]),
            ([limit[0] + 1, 700], (-150, 40), [2558, 700]),
            ([1600, limit[1] + 1], (60, 40), [1600, 1391]),
        ] {
            let last = Last { room, size: pixels.map(|v| v as f32), pixels: Some(pixels), at, scale: 1.0, ..FITTED };
            let (set, [x, y, right, bottom]) = first_place(Some(last), room, limit, 1.0, 1.0, [LEAST.0, LEAST.1], |_| true);
            assert_eq!(set, Some(fitted));
            assert!(inside([x + edge - 1, y, right - edge + 1, bottom - edge + 1], room));
        }
    }

    #[test]
    fn normal_words_get_his_size_back_after_a_reopen() {
        for pixels in [FITTED.pixels, Some([1650, 1031])] {
            let last = Last { pixels, ..FITTED };
            let (set, got) = first_place(Some(last), last.room, DESKTOP, 1.0, LARGEST, [LEAST.0, LEAST.1], |_| true);
            assert_eq!(set, pixels);
            let again = recorded(preferred(Some(last)), got, false, last.room, 1.0, LARGEST);
            assert_eq!(again.pixels, pixels);
            assert_eq!(reopened(again, 1.0), [0, 0, 1602, 851]);
        }
    }

    #[test]
    fn a_reachable_title_bar_doesnt_make_a_damaged_size_safe() {
        for pixels in [None, Some([6000, 4000]), Some([1, 1]), Some([3500, 2040])] {
            let last = Last { size: [6000.0, 4000.0], pixels, scale: 1.0, ..FITTED };
            assert_eq!(reopened(last, 1.0), FITTED.room);
        }
        let (_, got) = first_place(Some(Last { at: (-300, -100), ..FITTED }), FITTED.room, DESKTOP, 1.0, LARGEST, [LEAST.0, LEAST.1], |_| false);
        assert_eq!(got[1], 0);
        assert_eq!(got[0], 1 - resize_edge(1.0));
    }

    #[test]
    fn it_opens_whole_with_the_taskbar_on_any_edge() {
        for (work, scale) in works() {
            for text in [1.0, 1.15, 1.3] {
                let (line, edge) = (line(scale), resize_edge(scale));
                let likes = [(1416.0 * text * scale) as i32, (640.0 * text * scale) as i32];
                let (size, (x, y)) = opening(likes, None, work, line, edge);
                let [w, h] = size.unwrap_or(likes);
                // What he can see of it, from where the window goes and how big its picture is.
                let seen = [x + edge - line, y, x + edge + w + line, y + h + line];
                assert!(inside(seen, work), "{scale} {text} {work:?}: {seen:?}");
                assert_eq!(size.is_none(), likes[0] + 2 * line <= work[2] - work[0] && likes[1] + line <= work[3] - work[1], "only smaller when it has to be");
            }
        }
    }

    #[test]
    fn it_opens_where_it_was_and_whole() {
        for (work @ [left, top, right, bottom], scale) in works() {
            let (line, edge) = (line(scale), resize_edge(scale));
            for at in [(left, top), (left + 40, top + 30), (right - 300, bottom - 60), (left - 500, top - 20)] {
                let [w, h] = [(700.0 * scale) as i32, (400.0 * scale) as i32];
                let (size, (x, y)) = opening([w, h], Some(at), work, line, edge);
                let seen = [x + edge - line, y, x + edge + w + line, y + h + line];
                assert!(size.is_none() && inside(seen, work), "{scale} {work:?} {at:?}: {seen:?}");
                let fits = inside([at.0, at.1, at.0 + w + 2 * line, at.1 + h + line], work);
                assert!(!fits || (seen[0], seen[1]) == at, "a good place is kept");
            }
        }
    }

    #[test]
    fn all_of_it_goes_back_on_its_screen_and_a_good_place_is_kept() {
        for (work @ [left, top, right, bottom], _) in works() {
            for at in [(left - 900, top - 50), (right - 100, bottom - 100), (-32000, -32000), (right + 5000, 0)] {
                for size in [[1774, 802], [2124, 960], [4000, 4000]] {
                    assert!(inside(whole(at, size, work), work), "{at:?} {size:?} {work:?}");
                }
            }
            assert_eq!(whole((left + 7, top + 9), [900, 700], work), [left + 7, top + 9, left + 907, top + 709]);
        }
    }

    #[test]
    fn the_least_height_leaves_room_for_the_title_bar_winit_counts() {
        // 1366 by 768 at 125%, and 1920 by 1200 at 200%, each with its taskbar. The bar is 31 high, and the edge below it 8.
        for (work, scale) in [([0, 0, 1366, 708], 1.25), ([0, 0, 1920, 1104], 2.0)] {
            let least = LEAST.1.min(room_on(work, scale).1 - TITLE);
            assert!((least + 31.0 + EDGE) * scale <= (work[3] - work[1]) as f32, "{least}");
        }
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
