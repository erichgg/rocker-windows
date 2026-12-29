//! The map that's already open comes to the front when he clicks its row. The map does that itself, once a second copy of it has
//! asked. Rocker has the front at his click, so it lets the open one take it.
//!
//! Decision (29 December 2026, the owner: "let Rocker bring the map to the front"): Rocker gives its turn at the front to one
//! process, the installed map, by its number, and only on his click. The map raises its own window. Nothing else here may
//! touch a window, press a key, or name another program.
//!
//! Decision: Rocker doesn't ask the open map itself. The map has one answer for everybody who asks, and it doesn't say whom it's
//! for. So two quick clicks could take each other's, and one was lost or the map opened again after he had closed it.

use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, EnumWindows, GetWindowThreadProcessId, IsWindowVisible};

/// Let the installed map at `exe` take the front, if it's open. Call it at his click, just before the map is started. Whatever
/// this finds, the map is started as always.
pub fn may_take_front(exe: &Path) {
    // SAFETY: a plain call with a process number. Refused when Rocker isn't at the front, and then nothing changes.
    let_take_front(exe, |number| unsafe { AllowSetForegroundWindow(number); });
}

/// `may_take_front` for a test, with `give` in place of giving away Rocker's turn at the front.
#[doc(hidden)]
pub fn let_take_front(exe: &Path, give: impl FnOnce(u32)) {
    // The process stays open until this is done, so its number can't go to another program in between.
    if let Some((number, _process)) = open_map(exe) {
        give(number);
    }
}

struct Process(HANDLE);

impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: nobody uses it after this.
        unsafe { CloseHandle(self.0) };
    }
}

/// The process with a window he can see whose file is exactly this one. A program with the same name somewhere else isn't it.
fn open_map(exe: &Path) -> Option<(u32, Process)> {
    let whole = std::fs::canonicalize(exe).ok()?;
    let mut numbers: Vec<u32> = vec![];
    // SAFETY: the callback only runs inside this call, and gets the list it's meant for.
    unsafe { EnumWindows(Some(each), &raw mut numbers as LPARAM) };
    numbers.into_iter().find_map(|number| {
        // SAFETY: a plain call with a process number.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, number) };
        let process = (!process.is_null()).then_some(Process(process))?;
        let file = file_of(&process)?;
        // Its name first, so the disk is asked about one program and not about all of them.
        let same = file.file_name()?.eq_ignore_ascii_case(whole.file_name()?) && std::fs::canonicalize(&file).ok()? == whole;
        // SAFETY: the handle is open.
        let runs = same && unsafe { WaitForSingleObject(process.0, 0) } == WAIT_TIMEOUT;
        runs.then_some((number, process))
    })
}

unsafe extern "system" fn each(window: HWND, list: LPARAM) -> i32 {
    // SAFETY: `list` is the list in open_map, which waits for this.
    let numbers = unsafe { &mut *(list as *mut Vec<u32>) };
    let mut number = 0;
    // SAFETY: a window that has gone gives no process.
    if unsafe { IsWindowVisible(window) != 0 && GetWindowThreadProcessId(window, &mut number) != 0 } && !numbers.contains(&number) {
        numbers.push(number);
    }
    1
}

fn file_of(process: &Process) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let (mut path, mut size) = ([0u16; 1024], 1024);
    // SAFETY: the size is the buffer's, and the handle is open.
    let got = unsafe { QueryFullProcessImageNameW(process.0, 0, path.as_mut_ptr(), &mut size) } != 0;
    got.then(|| std::ffi::OsString::from_wide(&path[..size as usize]).into())
}
