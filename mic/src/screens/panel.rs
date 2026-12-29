//! The microphone panel, over the icon. It lives on the thread that every small window in the tray shares, and it's made
//! when it opens and dropped when it closes.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use desk_search::stage;
use desk_tools::sound::{self, Sound};
use slint::winit_030::winit::dpi::{PhysicalPosition, PhysicalSize};
use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, ModelRc, Timer, TimerMode, VecModel};
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

use super::icon::Handle;
use super::words::{Dot, Tone, Words};
use super::Switch;
use crate::Log;
use crate::made::Made;

#[allow(clippy::all)]
mod ui {
    slint::include_modules!();
}
pub use ui::{Mic, PanelWindow, RowWindow};

/// The mockup's text size. Everything else is a multiple of it.
pub const REM: f32 = 15.0;
/// The space kept between the panel and the taskbar or the edge of the screen.
const GAP: f32 = 10.0;
/// The click on the icon that takes the keyboard away also asks for the panel. That one means "close".
const SAME_CLICK: Duration = Duration::from_millis(300);
/// How often an open panel looks again, for "Listening, 12 min", and for apps that start and quit.
const AGAIN: Duration = Duration::from_secs(5);

/// Everything the panel shows, except the volume.
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub words: Words,
    pub keys: String,
    pub switches: Vec<Switch>,
}

/// So the icon's thread never starts the windows' thread only to find that nothing's open.
static SHOWN: AtomicBool = AtomicBool::new(false);
static OPENED: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Source { Icon, Dock, Shortcut, Settings }

struct Open {
    source: Source,
    number: u64,
    win: PanelWindow,
    view: View,
    fixture: bool,
    _again: Timer,
    _sound: Option<Sound>,
}

thread_local! {
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
    static LEFT: Cell<Option<(Source, Instant)>> = const { Cell::new(None) };
}

pub fn is_open() -> bool {
    SHOWN.load(Relaxed)
}

/// Open it over this point, or close it.
pub(super) fn toggle(mic: Handle, view: View, at: (i32, i32), made: Option<Made>, log: Log, source: Source) {
    let say = log.clone();
    let went = stage::run(move || {
        if SHOWN.load(Relaxed) {
            let same = OPEN.with_borrow(|slot| slot.as_ref().is_some_and(|o| o.source == source));
            if same && source != Source::Settings { return close(); }
            OPEN.with_borrow_mut(|slot| {
                if let Some(open) = slot {
                    open.source = source;
                    let global = open.win.global::<ui::Mic>();
                    global.set_direct(source == Source::Settings);
                    global.set_more(source == Source::Settings);
                    stage::keyboard_to(&open.win, |_| {});
                }
            });
            return;
        }
        if LEFT.take().is_some_and(|(from, t)| from == source && source != Source::Settings && t.elapsed() < SAME_CLICK) {
            return;
        }
        if let Err(e) = open(mic, view, at, made, log.clone(), source) {
            log(&format!("FAILED mic: its panel can't open: {e}"));
            close();
        }
    });
    if let Err(e) = went {
        say(&format!("FAILED mic: its panel can't open: {e}"));
    }
}

/// Show this in the open panel.
pub(super) fn fill(view: View) {
    let _ = stage::run(move || {
        OPEN.with_borrow_mut(|open| {
            if let Some(open) = open
                && open.view != view
            {
                put(&open.win, &view, Some(&open.view), open.fixture);
                open.view = view;
            }
        });
    });
}

fn put(win: &PanelWindow, new: &View, was: Option<&View>, fixture: bool) {
    let (mic, w) = (win.global::<ui::Mic>(), &new.words);
    mic.set_muted(w.muted);
    mic.set_tone(tone(w.tone));
    mic.set_head((&w.head).into());
    mic.set_sub((&w.sub).into());
    mic.set_button(w.button.into());
    mic.set_covers(w.covers.into());
    mic.set_keys((&new.keys).into());
    // A new list makes new lines, and a switch that's just been pressed would lose the keyboard.
    if was.is_none_or(|was| was.words.lines != w.lines) {
        let lines = w.lines.iter().map(|l| {
            let icon = if fixture { None } else { l.program.as_deref().and_then(picture) };
            ui::MicLine { name: (&l.name).into(), says: (&l.says).into(), dot: l.dot as i32, has_icon: icon.is_some(), icon: icon.unwrap_or_default() }
        });
        mic.set_lines(ModelRc::new(VecModel::from_iter(lines)));
    }
    if was.is_none_or(|was| was.switches != new.switches) {
        let all: Vec<_> = new.switches.iter().map(|s| ui::MicSwitch { id: (&s.id).into(), text: (&s.text).into(), on: s.on }).collect();
        let shown = mic.get_switches();
        if slint::Model::row_count(&shown) == all.len() {
            all.into_iter().enumerate().for_each(|(i, s)| slint::Model::set_row_data(&shown, i, s));
        } else {
            mic.set_switches(ModelRc::new(VecModel::from(all)));
        }
    }
}

/// An app's own picture, read from its program once and kept, so opening the panel again reads nothing.
pub fn picture(program: &str) -> Option<slint::Image> {
    thread_local! {
        static KEPT: RefCell<std::collections::HashMap<String, Option<slint::Image>>> = RefCell::default();
    }
    KEPT.with_borrow_mut(|kept| {
        let read = || {
            let p = desk_tools::program::picture(program, 0, 40)?;
            Some(slint::Image::from_rgba8_premultiplied(slint::SharedPixelBuffer::clone_from_slice(&p.rgba, p.size as u32, p.size as u32)))
        };
        kept.entry(program.into()).or_insert_with(read).clone()
    })
}

/// As the .slint has it.
pub fn tone(tone: Tone) -> i32 {
    match tone {
        Tone::Good => 0,
        Tone::Bad => 1,
        Tone::Muted => 2,
    }
}

const _: () = assert!(Dot::Listening as i32 == 0 && Dot::Open as i32 == 1 && Dot::Closed as i32 == 2);

/// The panel, filled in and not shown. `room` is the most height there is for it, before scaling.
pub fn build(view: &View, room: f32) -> Result<PanelWindow, slint::PlatformError> {
    build_in(view, room, crate::fixture_mode())
}

fn build_in(view: &View, room: f32, fixture: bool) -> Result<PanelWindow, slint::PlatformError> {
    let win = PanelWindow::new()?;
    rocker_theme::wear!(win, ui::T);
    stage::follow_theme(&win);
    win.global::<ui::T>().set_rem(REM * rocker_theme::now().text);
    win.set_room(room);
    put(&win, view, None, fixture);
    Ok(win)
}

/// For pictures: what the volume says, and which page is open.
#[doc(hidden)]
pub fn pretend(win: &PanelWindow, volume: f32, more: bool) {
    win.global::<ui::Mic>().set_volume(volume);
    win.global::<ui::Mic>().set_more(more);
}

/// For pictures: the row for Desk Control's own panel, at that panel's text size.
#[doc(hidden)]
pub fn row(words: &Words) -> Result<RowWindow, slint::PlatformError> {
    let win = RowWindow::new()?;
    rocker_theme::wear!(win, ui::T);
    let mic = win.global::<ui::Mic>();
    mic.set_muted(words.muted);
    mic.set_tone(tone(words.tone));
    mic.set_head((&words.head).into());
    Ok(win)
}

/// How big it opens, for this many apps. The .slint has the same sum, and only that one counts once it's open.
fn first_size(lines: usize, room: f32) -> [f32; 2] {
    let rest = 139.0 + 47.0;
    let fits = ((room - rest) / 32.0).floor().min(lines as f32).max(1.0);
    [336.0, rest + fits * 32.0]
}

fn open(mic: Handle, view: View, at: (i32, i32), made: Option<Made>, log: Log, source: Source) -> Result<(), String> {
    let (work, scale) = screen(at);
    let dock = at == Handle::DOCK;
    let bar = Handle::dock_top(work, scale);
    let place = move |size: [f32; 2]| {
        let size = size.map(|v| (v * scale).round() as i32);
        let point = if dock { Handle::above_dock(work, scale, size, bar) } else { beside(at, size, work, (GAP * scale) as i32) };
        (point, size.map(|v| v as u32))
    };
    let room = if dock { (bar - work[1]) as f32 / scale - 8.0 - GAP } else { (work[3] - work[1]) as f32 / scale - 2.0 * GAP };
    // The toolkit asks where it goes when it's made, which is before it can say how tall it is.
    let (to, size) = place(first_size(view.words.lines.len(), room));
    stage::place_next([to.0, to.1], size);
    let fixture = made.is_some() || crate::fixture_mode();
    let win = build_in(&view, room, fixture).map_err(|e| e.to_string())?;
    let number = OPENED.fetch_add(1, Relaxed);
    let global = win.global::<ui::Mic>();
    global.set_direct(source == Source::Settings);
    global.set_more(source == Source::Settings);
    global.on_press(move || mic.toggle());
    global.on_close(close);
    global.on_flip(move |id| {
        let place = OPEN.with_borrow(|o| o.as_ref().and_then(|o| o.view.switches.iter().position(|s| s.id == id.as_str())));
        place.into_iter().for_each(|p| mic.flip(p));
    });
    let sound = volume(&win, made, &log);

    let weak = win.as_weak();
    win.on_resized(move || {
        let Some(win) = weak.upgrade() else { return };
        let (to, size) = place([win.get_wide(), win.get_tall()]);
        win.window().with_winit_window(|w| {
            let _ = w.request_inner_size(PhysicalSize::new(size[0], size[1]));
            w.set_outer_position(PhysicalPosition::new(to.0, to.1));
        });
    });
    // Only this one: the last thing a closed window hears is that it lost the keyboard, and the next may be open by then.
    let lost = move || {
        if let Some(source) = OPEN.with_borrow(|o| o.as_ref().filter(|o| o.number == number).map(|o| o.source)) {
            LEFT.set(Some((source, Instant::now())));
            close();
        }
    };
    stage::listen(win.window(), lost, || {});
    let again = Timer::default();
    again.start(TimerMode::Repeated, AGAIN, move || mic.refresh());
    let shown = win.show();
    let ours = win.clone_strong();
    OPEN.set(Some(Open { source, number, win, view, fixture, _again: again, _sound: sound }));
    SHOWN.store(true, Relaxed);
    shown.map_err(|e| e.to_string())?;
    ours.invoke_start();
    // The list can grow before the toolkit has really made the window, and then there was nothing to move yet.
    let made = ours.clone_strong();
    let _ = slint::spawn_local(async move {
        if made.window().winit_window().await.is_ok() {
            made.invoke_resized();
        }
    });
    stage::keyboard_to(&ours, move |why| log(&format!("FAILED mic: its panel didn't get the keyboard, so it stays open until he clicks it and then something else: {why}")));
    // Something may have changed between the asking and now.
    mic.refresh();
    Ok(())
}

/// Volume of the current output, or the stand-in.
fn volume(win: &PanelWindow, made: Option<Made>, log: &Log) -> Option<Sound> {
    let global = win.global::<ui::Mic>();
    if let Some(made) = made {
        global.set_volume(made.get().volume);
        let weak = win.as_weak();
        global.on_set_volume(move |v| {
            made.get().volume = v;
            if let Some(win) = weak.upgrade() {
                win.global::<ui::Mic>().set_volume(v);
            }
        });
        return None;
    }
    let weak = win.as_weak();
    let sound = Sound::start(log.clone(), move |now| {
        let _ = weak.upgrade_in_event_loop(move |win| {
            let mic = win.global::<ui::Mic>();
            let (name, full) = now.output_labels();
            mic.set_output_name(name.into());
            mic.set_output_full(full.into());
            mic.set_has_volume(now.output.is_some());
            mic.set_volume(now.volume);
        });
    });
    let (ask, weak) = (sound.asker(), win.as_weak());
    global.on_set_volume(move |v| {
        ask(sound::Ask::Volume(None, v));
        // At once, because Windows' own answer comes a moment behind his hand.
        if let Some(win) = weak.upgrade() {
            win.global::<ui::Mic>().set_volume(v);
        }
    });
    Some(sound)
}

pub(super) fn close() {
    let Some(open) = OPEN.with(|o| o.try_borrow_mut().ok().and_then(|mut o| o.take())) else { return };
    SHOWN.store(false, Relaxed);
    let _ = open.win.hide();
    // This may be one of its own callbacks, so it's only dropped once that's over.
    Timer::single_shot(Duration::ZERO, move || {
        drop(open);
        stage::give_back();
    });
}

/// For when the whole program ends.
pub(super) fn close_and_wait() {
    if !is_open() {
        return;
    }
    let (done, wait) = channel();
    let job = move || {
        close();
        let _ = done.send(());
    };
    if stage::run(job).is_ok() {
        let _ = wait.recv_timeout(Duration::from_secs(3));
    }
}

/// Do something with the open one. For tests.
#[doc(hidden)]
pub fn with<T: Send + 'static>(job: impl FnOnce(&PanelWindow) -> T + Send + 'static) -> Option<T> {
    if !is_open() {
        return None;
    }
    let (say, hear) = channel();
    let ask = move || {
        // Not while it's borrowed, because what the job presses may need it.
        let win = OPEN.with_borrow(|o| o.as_ref().map(|o| o.win.clone_strong()));
        let _ = say.send(win.map(|w| job(&w)));
    };
    stage::run(ask).ok()?;
    hear.recv_timeout(Duration::from_secs(5)).ok().flatten()
}

/// The work area of the icon's own screen, and that screen's scaling. After app/src/panel.rs, like `beside`.
fn screen((x, y): (i32, i32)) -> ([i32; 4], f32) {
    let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let (mut dpi, mut same) = (96, 96);
    unsafe {
        let point = if (x, y) == Handle::DOCK { POINT::default() } else { POINT { x, y } };
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        let _ = GetMonitorInfoW(monitor, &mut screen);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
    }
    let work = if (x, y) == Handle::DOCK { screen.rcMonitor } else { screen.rcWork };
    ([work.left, work.top, work.right, work.bottom], dpi as f32 / 96.0)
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
    fn both_panels_leave_eight_above_the_dock_and_fourteen_on_the_right() {
        assert_eq!(Handle::above_dock([0, 0, 1920, 1080], 1.0, [300, 400], 1032), (1606, 624));
        assert_eq!(Handle::above_dock([0, 0, 2560, 1440], 1.5, [450, 600], 1348), (2089, 736));
    }

    #[test]
    fn it_stays_on_the_screen_and_clear_of_the_taskbar() {
        let (size, below) = ([336, 283], [0, 0, 2560, 1392]);
        assert_eq!(beside((2300, 1416), size, below, 10), (2132, 1099), "over an icon in the taskbar");
        assert_eq!(beside((2550, 1416), size, below, 10), (2214, 1099), "in the corner");
        assert_eq!(beside((2300, 20), size, [0, 48, 2560, 1440], 10), (2132, 58), "with the taskbar at the top");
        assert_eq!(beside((-100, 1416), size, [-1920, 0, 0, 1392], 10), (-346, 1099), "on a second screen to the left");
    }
}
