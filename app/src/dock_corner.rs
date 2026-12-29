use std::cell::RefCell;

use desk_search::stage::{self, Screen};
use slint::winit_030::WinitWindowAccessor;
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::{ComponentHandle, Image};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::dock_session::MicState;

#[allow(deprecated)]
mod ui {
    slint::slint! { export { DockCorner } from "ui/dock_corner.slint"; }
}

thread_local! {
    static CORNER: RefCell<Option<(MicState, ui::DockCorner)>> = const { RefCell::new(None) };
}

pub fn update(state: Option<MicState>) {
    let shows = state.is_some();
    let job = move || CORNER.with(|corner| {
        let mut corner = corner.borrow_mut();
        if corner.as_ref().map(|(mic, _)| mic) == state.as_ref() { return; }
        if let Some((_, old)) = corner.take() { let _ = old.hide(); }
        let Some(state) = state else { return; };
        let screen = Screen::of(windows::Win32::Foundation::HWND(std::ptr::null_mut()));
        let size = if state.more > 0 { [103.0, 34.0] } else { [72.0, 34.0] }.map(|n| (n * screen.scale).round() as u32);
        let gap = (14.0 * screen.scale).round() as i32;
        let at = [screen.at[0] + screen.size[0] - size[0] as i32 - gap, screen.work_bottom - size[1] as i32 - gap];
        stage::place_next_quietly(at, size);
        let Ok(window) = stage::microphone_warning(ui::DockCorner::new) else { return; };
        let _com = desk_search::apps::Com::new();
        let px = (22.0 * screen.scale).round() as i32;
        let icon = if state.program.is_empty() { None } else {
            desk_search::apps::picture(&state.program, px, px, windows::Win32::UI::Shell::SIIGBF_ICONONLY).ok()
        };
        window.set_mark(if state.more > 0 { format!("+{}", state.more) } else if icon.is_none() { "?".into() } else { String::new() }.into());
        window.set_app_icon(icon.as_ref().map(desk_search::window::image).unwrap_or_else(Image::default));
        window.set_label(if state.mode == "live" { format!("{} is listening", state.app) } else { "Microphone status unknown".into() }.into());
        if stage::microphone_warning(|| window.show()).is_err() { return; }
        let ready = window.clone_strong();
        let _ = slint::spawn_local(async move {
            let Ok(native) = ready.window().winit_window().await else { return; };
            let Ok(RawWindowHandle::Win32(native)) = native.window_handle().map(|handle| handle.as_raw()) else { return; };
            let hwnd = native.hwnd.get() as _;
            // Safety: applies click-through and no-activate to this process's own warning window.
            unsafe {
                let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | (WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE) as isize);
                SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
            }
            ready.set_refresh(true);
        });
        *corner = Some((state, window));
    });
    if shows {
        let _ = stage::run(job);
    } else {
        // Closing an absent warning must not start Slint or keep a tray-only session warm.
        let _ = slint::invoke_from_event_loop(job);
    }
}
