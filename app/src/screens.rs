//! Connects the brightness sliders on the pages to the monitors. brightness.rs does the talking, on threads of its own, and
//! nothing here waits for it or sets a level that he didn't.

use std::cell::{Cell, RefCell};

use slint::ComponentHandle;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};

use crate::brightness::{Brightness, Waits, cable};
use crate::tools::steady;
use crate::{DeskWindow, ScreenRow, Screens, single};

thread_local! {
    // Only the thread that draws has these. Letting go of the first one ends its threads.
    static ALL: RefCell<Option<Brightness>> = const { RefCell::new(None) };
    /// Which screen the window was on when the rows were last filled in.
    static ON: Cell<isize> = const { Cell::new(0) };
}

fn with(run: impl FnOnce(&Brightness)) {
    ALL.with(|all| if let Some(all) = &*all.borrow() { run(all) });
}

pub fn connect(ui: &DeskWindow) {
    let weak = ui.as_weak();
    let tell = move || { let _ = steady::show(&weak, |ui| put(&ui)); };
    ALL.with(|all| *all.borrow_mut() = Some(Brightness::new(cable::pick(), Waits::default(), tell)));
    let screens = ui.global::<Screens>();
    screens.on_look(|| with(Brightness::look));
    screens.on_held(|id| with(|all| all.hold(&id)));
    let weak = ui.as_weak();
    screens.on_moved(move |_, level| {
        with(|all| all.drag(level));
        // The number he's at is already the row's own, so nothing jumps when he lets go.
        if let Some(ui) = weak.upgrade() { put(&ui); }
    });
    screens.on_let_go(|| with(Brightness::let_go));
}

/// The rows as they are now. The same rows stay where they are, because a new list would end the hold he's in.
fn put(ui: &DeskWindow) {
    let here = single::ours().and_then(place);
    let screens = ui.global::<Screens>();
    with(|all| {
        let rows = all.rows().into_iter().map(|r| ScreenRow {
            here: Some(r.at) == here,
            main: r.main,
            id: r.id.into(),
            name: r.name.into(),
            level: r.level,
            note: r.note.into(),
        });
        steady::fill(screens.get_rows(), rows.collect(), |rows| screens.set_rows(rows));
    });
}

/// A screen came or went, or the PC woke up. Only asked again when a page has already asked.
pub fn look(ui: &DeskWindow) {
    use slint::Model;
    if ui.global::<Screens>().get_rows().row_count() > 0 { with(Brightness::look); }
}

/// The window may be on another screen now.
pub fn moved(ui: &DeskWindow, window: HWND) {
    // SAFETY: it only asks which screen the window is on.
    let on = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) } as isize;
    if ON.with(|was| was.replace(on)) != on { put(ui); }
}

/// Where the window's screen is on the desktop.
fn place(window: HWND) -> Option<[i32; 4]> {
    let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: a record of our own, with its size in it.
    let known = unsafe { GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut screen) } != 0;
    known.then_some([screen.rcMonitor.left, screen.rcMonitor.top, screen.rcMonitor.right, screen.rcMonitor.bottom])
}
