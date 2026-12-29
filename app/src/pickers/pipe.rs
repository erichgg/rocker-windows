//! The main window makes one local pipe per page visit. The notification
//! contains only its number. Both ends check the connected process against
//! the running Rocker window and executable before exchanging any data.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION};
use windows_sys::Win32::System::Pipes::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, PostMessageW, WM_APP};

use crate::{single, tray};

pub const OPEN: u32 = WM_APP + 72;
const LIMIT: usize = 12 * 1024 * 1024;
const ASK: usize = 128 * 1024;
const DELAY: Duration = Duration::from_millis(8);

fn name(pid: u32, number: u32) -> String {
    format!(r"\\.\pipe\Rocker-page-{pid}-{number}")
}

fn verified(window: HWND, pid: u32) -> bool {
    let mut owner = 0;
    // SAFETY: Windows checks the handle and writes a single process ID.
    unsafe { GetWindowThreadProcessId(window, &mut owner) };
    let path = desk_tools::program::path_of;
    pid != 0 && pid == owner && path(pid).zip(path(std::process::id())).is_some_and(|(a, b)| a == b)
}

/// The tray end blocks only its own worker, which exits on a broken pipe.
pub fn tray_end(pid: u32, number: u32) -> io::Result<File> {
    if !single::marked().is_some_and(|window| verified(window, pid)) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let file = OpenOptions::new().read(true).write(true).security_qos_flags(SECURITY_IDENTIFICATION).open(name(pid, number))?;
    let mut server = 0;
    // SAFETY: an open local pipe handle and an output DWORD.
    if unsafe { GetNamedPipeServerProcessId(file.as_raw_handle(), &mut server) } == 0 || server != pid {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

pub fn request(file: &mut File) -> io::Result<Vec<u8>> {
    let mut count = [0; 4];
    file.read_exact(&mut count)?;
    let count = u32::from_le_bytes(count) as usize;
    if count == 0 || count > ASK {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; count];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn send(file: &mut File, data: &[u8], limit: usize) -> io::Result<()> {
    if data.len() > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    file.write_all(&(data.len() as u32).to_le_bytes())?;
    file.write_all(data)
}

pub fn reply(file: &mut File, data: &[u8]) -> io::Result<()> {
    send(file, data, LIMIT)
}

fn check(start: Instant, closed: &AtomicBool) -> io::Result<()> {
    if closed.load(Ordering::Acquire) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    if start.elapsed() >= Duration::from_secs(6) {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(())
}

pub fn window_end(closed: &AtomicBool, search: bool, owner: &AtomicU32) -> io::Result<File> {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    let start = Instant::now();
    let pid = std::process::id();
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let wide: Vec<_> = name(pid, number).encode_utf16().chain([0]).collect();
    // SAFETY: NUL-terminated name, default non-inheritable permissions, one owner.
    let handle = unsafe {
        CreateNamedPipeW(
            wide.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_REJECT_REMOTE_CLIENTS | PIPE_NOWAIT,
            1,
            (ASK + 4) as u32,
            256 * 1024,
            0,
            null(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: from here on only file owns the handle.
    let file = unsafe { File::from_raw_handle(handle) };
    let mut requested = None;
    let tray = loop {
        check(start, closed)?;
        if let Some(window) = tray::running() && single::marked().is_some() {
            if !search { break window; }
            // A busy tray hasn't answered yet. A newly started one may
            // have missed the settings message while it had no window.
            match tray::search_words() {
                Some("Off") if requested != Some(window) => {
                    tray::ask("settings");
                    requested = Some(window);
                }
                None | Some("Off") => {}
                Some(_) => break window,
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    // SAFETY: the tray receives only two integers. No pointers cross processes.
    if unsafe { PostMessageW(tray, OPEN, pid as usize, number as isize) } == 0 {
        return Err(io::Error::last_os_error());
    }
    loop {
        check(start, closed)?;
        let mut client = 0;
        // SAFETY: an open local pipe handle and an output DWORD.
        if unsafe { GetNamedPipeClientProcessId(handle, &mut client) } != 0 && client != 0 {
            if !verified(tray, client) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            owner.store(client, Ordering::Release);
            return Ok(file);
        }
        std::thread::sleep(DELAY);
    }
}

pub fn connected(file: &File) -> bool {
    // SAFETY: no data is read. A broken pipe is visible even while idle.
    unsafe { PeekNamedPipe(file.as_raw_handle(), null_mut(), 0, null_mut(), null_mut(), null_mut()) != 0 }
}

/// Wait only while a request is in flight. The worker sleeps on its channel
/// between requests. Dropping the page cancels a slow visit independently.
pub fn exchange(file: &mut File, bytes: &[u8], closed: &AtomicBool) -> io::Result<Vec<u8>> {
    let start = Instant::now();
    check(start, closed)?;
    send(file, bytes, ASK)?;
    let mut fill = |mut dest: &mut [u8]| -> io::Result<()> {
        while !dest.is_empty() {
            check(start, closed)?;
            let mut ready = 0;
            // SAFETY: only the byte count is requested. The file stays open.
            if unsafe { PeekNamedPipe(file.as_raw_handle(), null_mut(), 0, null_mut(), &mut ready, null_mut()) } == 0 {
                return Err(io::Error::last_os_error());
            }
            if ready == 0 {
                std::thread::sleep(DELAY);
                continue;
            }
            let count = dest.len().min(ready as usize);
            file.read_exact(&mut dest[..count])?;
            dest = &mut dest[count..];
        }
        Ok(())
    };
    let mut count = [0; 4];
    fill(&mut count)?;
    let count = u32::from_le_bytes(count) as usize;
    if count == 0 || count > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut reply = vec![0; count];
    fill(&mut reply)?;
    Ok(reply)
}
