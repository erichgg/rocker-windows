//! winit passes the last movement position to Slint on button events. Synchronize
//! it with the actual client coordinates before dispatch, as in Rocker 45930f0.
use std::cell::Cell;

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::*;

pub fn lands_where_it_is() {
    thread_local!(static ON: Cell<bool> = const { Cell::new(false) });
    if !ON.get() {
        // SAFETY: only this thread's own messages, and Windows takes it away when the thread ends.
        ON.set(unsafe { SetWindowsHookExW(WH_GETMESSAGE, Some(before), None, GetCurrentThreadId()) }.is_ok());
    }
}

unsafe extern "system" fn before(code: i32, taken: WPARAM, message: LPARAM) -> LRESULT {
    // SAFETY: Windows hands over one MSG for as long as this call lasts.
    unsafe {
        // Not for a message that's only looked at, or it would be told twice.
        if code == HC_ACTION as i32 && taken.0 as u32 == PM_REMOVE.0 {
            let m = &*(message.0 as *const MSG);
            if matches!(m.message, WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_RBUTTONDBLCLK
                | WM_MBUTTONDOWN | WM_MBUTTONUP | WM_MBUTTONDBLCLK) {
                SendMessageW(m.hwnd, WM_MOUSEMOVE, Some(m.wParam), Some(m.lParam));
            }
        }
        CallNextHookEx(None, code, taken, message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use windows::Win32::Foundation::HWND;
    use windows::core::w;

    thread_local!(static HEARD: RefCell<Vec<(u32, isize)>> = const { RefCell::new(Vec::new()) });

    unsafe extern "system" fn hear(window: HWND, message: u32, a: WPARAM, b: LPARAM) -> LRESULT {
        if matches!(message, WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP) {
            HEARD.with_borrow_mut(|h| h.push((message, b.0)));
        }
        unsafe { DefWindowProcW(window, message, a, b) }
    }

    /// A window made only for messages, so nothing shows and the real pointer isn't used.
    #[test]
    fn a_press_with_no_move_before_it_brings_its_own_place() {
        unsafe {
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(hear), lpszClassName: w!("Map press test"), ..Default::default() });
            let made = CreateWindowExW(Default::default(), w!("Map press test"), None, Default::default(), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None).unwrap();
            let press = |x: isize, y: isize| {
                HEARD.take();
                let at = LPARAM(y << 16 | x);
                PostMessageW(Some(made), WM_LBUTTONDOWN, WPARAM(1), at).unwrap();
                PostMessageW(Some(made), WM_LBUTTONUP, WPARAM(0), at).unwrap();
                let mut m = MSG::default();
                while PeekMessageW(&mut m, None, 0, 0, PM_NOREMOVE).as_bool() && PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&m);
                }
                (HEARD.take(), at.0)
            };
            let (heard, at) = press(30, 40);
            assert_eq!(heard, [(WM_LBUTTONDOWN, at), (WM_LBUTTONUP, at)], "Windows says nothing of a move by itself");
            lands_where_it_is();
            lands_where_it_is(); // a second window on the same thread
            let (heard, at) = press(50, 60);
            assert_eq!(heard, [(WM_MOUSEMOVE, at), (WM_LBUTTONDOWN, at), (WM_MOUSEMOVE, at), (WM_LBUTTONUP, at)]);
            DestroyWindow(made).unwrap();
        }
    }
}
