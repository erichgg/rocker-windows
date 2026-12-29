//! Let a worker sleep until either its channel or Windows has news.
//! The directory is watched before reading. This also catches a file
//! replaced by renaming a temporary file, which is how settings are saved.
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::time::Duration;
use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects};

pub struct Sender<T>(mpsc::Sender<T>, Option<Arc<OwnedHandle>>);
pub struct Inbox<T>(pub mpsc::Receiver<T>, Option<Arc<OwnedHandle>>);

pub fn channel<T>() -> (Sender<T>, Inbox<T>) {
    let (tx, rx) = mpsc::channel();
    // SAFETY: an unnamed auto-reset event, shared only by these channel ends.
    let event = unsafe {
        let h = CreateEventW(std::ptr::null(), 0, 0, std::ptr::null());
        (!h.is_null()).then(|| Arc::new(OwnedHandle::from_raw_handle(h)))
    };
    (Sender(tx, event.clone()), Inbox(rx, event))
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self { Self(self.0.clone(), self.1.clone()) }
}

impl<T> Sender<T> {
    pub fn send(&self, item: T) -> Result<(), mpsc::SendError<T>> {
        self.0.send(item)?;
        if let Some(event) = &self.1 {
            // SAFETY: the event stays owned through the call.
            unsafe { SetEvent(event.as_raw_handle()); }
        }
        Ok(())
    }
}

pub struct Folder(HANDLE);

impl Folder {
    pub fn new(home: &Path) -> Option<Self> {
        let path: Vec<u16> = home.as_os_str().encode_wide().chain([0]).collect();
        let filter = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE;
        // SAFETY: terminated path. The handle stays local to this worker.
        let h = unsafe { FindFirstChangeNotificationW(path.as_ptr(), 0, filter) };
        (h != INVALID_HANDLE_VALUE && !h.is_null()).then(|| Self(h))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        // SAFETY: only the owner closes a successfully opened notification.
        unsafe { FindCloseChangeNotification(self.0); }
    }
}

impl<T> Inbox<T> {
    /// Timeout means check the files or do the timed work. If notifications
    /// fail, revert to the previous polling interval. Both owners send an
    /// explicit stop message, even when no timer is active.
    pub fn wait(&self, folder: &mut Option<Folder>, timeout: Option<Duration>, fallback: Duration, changed: impl Fn() -> bool) -> Result<T, mpsc::RecvTimeoutError> {
        let start = std::time::Instant::now();
        while let (Some(event), Some(dir)) = (&self.1, folder.as_ref()) {
            match self.0.try_recv() {
                Ok(item) => return Ok(item),
                Err(mpsc::TryRecvError::Disconnected) => return Err(mpsc::RecvTimeoutError::Disconnected),
                Err(mpsc::TryRecvError::Empty) => {}
            }
            let ms = timeout.map_or(INFINITE, |t| t.saturating_sub(start.elapsed()).as_millis().min(u128::from(INFINITE - 1)) as u32);
            let handles = [event.as_raw_handle(), dir.0];
            // SAFETY: both handles remain owned and valid throughout the wait.
            match unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, ms) } {
                WAIT_OBJECT_0 => continue, // several sends may share one signal
                WAIT_TIMEOUT => return Err(mpsc::RecvTimeoutError::Timeout),
                n if n == WAIT_OBJECT_0 + 1 => {
                    // SAFETY: re-arm before reading so a second change isn't lost.
                    if unsafe { FindNextChangeNotification(dir.0) } == 0 {
                        *folder = None;
                    } else if !changed() && timeout.is_none_or(|t| start.elapsed() < t) {
                        continue;
                    }
                }
                _ => *folder = None,
            }
            return Err(mpsc::RecvTimeoutError::Timeout);
        }
        self.0.recv_timeout(timeout.unwrap_or(fallback).min(fallback))
    }
}
