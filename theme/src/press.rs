//! A press counts where it lands. The window toolkit hears of a press without its place, and takes the last place the
//! pointer was seen moving. A window that opens or moves under a pointer that's resting hasn't seen it move, so the first
//! press went to the wrong place or nowhere, and the second one worked.
//! A stationary pointer needs a position update too.
//!
//! Windows does say where each press landed. So just before the toolkit gets one, it's told the pointer is there. When it
//! knew that already, it does nothing.

use std::cell::Cell;

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::*;

/// A row keeps its own ticket only if the press ends in a click. No name or
/// clipboard text leaves that row. A different row gets a different ticket.
#[derive(Default)]
pub struct RowClicks(Cell<Option<(i32, std::time::Instant, f32, f32)>>);

impl RowClicks {
    pub fn down(&self, last: i32, x: f32, y: f32) -> i32 {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
        let now = std::time::Instant::now();
        let ticket = self.0.get().and_then(|(id, ..)| id.checked_add(1)).unwrap_or(1);
        if let Some((id, when, px, py)) = self.0.replace(Some((ticket, now, x, y))) {
            // Keep Slint's ten logical pixels. Windows supplies the time limit.
            if id == last && now.duration_since(when).as_millis() <= unsafe { GetDoubleClickTime() } as u128
                && (x - px).powi(2) + (y - py).powi(2) < 100.0
            {
                return -1;
            }
        }
        ticket
    }
}

/// For every window of this thread, open or not yet. [`crate::wear!`] calls it, so a new window can't be left out.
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

    #[test]
    fn only_two_clicks_on_the_same_row_within_ten_logical_pixels() {
        let clicks = RowClicks::default();
        let first = clicks.down(0, 0., 0.);
        let second = clicks.down(first, 6., 0.);
        assert!(second < 0);
        let third = clicks.down(second, 6., 0.);
        assert!(third > 0);
        let far = clicks.down(third, 12., 8.);
        assert!(far > 0);
        let other_row = clicks.down(0, 12., 8.);
        assert!(other_row > 0 && clicks.down(far, 12., 8.) > 0);
    }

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
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(hear), lpszClassName: w!("Rocker press test"), ..Default::default() });
            let made = CreateWindowExW(Default::default(), w!("Rocker press test"), None, Default::default(), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None).unwrap();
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
