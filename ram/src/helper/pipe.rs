//! Where Desk Control asks. One caller, one message, one answer. It's open to one Windows user, on this PC only, and to the
//! programs named when it was installed.

use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::*;
use windows_sys::Win32::System::Threading::*;

use crate::guard::Result;
use crate::job::{Job, Pc};
use crate::wide;
use crate::wire::{ANSWER_SIZE, ASK_SIZE, Answer, Ask, GOT_IT};

/// Who may ask, from the service's own settings, which only an administrator can change.
pub struct Allowed {
    /// The Windows user, as Windows numbers them.
    pub user: String,
    pub programs: Vec<String>,
}

/// It ends once nobody has asked for this long. Starting again takes a moment, and at rest nothing is running.
pub const IDLE: Duration = Duration::from_secs(10);
/// A caller that says nothing, or never takes its answer, is hung up on.
const PATIENCE: u32 = 1000;
/// No faster than this, whoever asks.
const GAP: Duration = Duration::from_millis(30);

pub struct Event(pub HANDLE);

// Windows' own events may be used from any thread.
unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl Event {
    pub fn new() -> Event {
        Event(unsafe { CreateEventW(null(), 1, 0, null()) })
    }

    pub fn set(&self) {
        unsafe { SetEvent(self.0) };
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

pub struct Door {
    pipe: HANDLE,
    happened: Event,
}

impl Drop for Door {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.pipe) };
    }
}

enum Waited {
    Got(usize),
    TooLong,
    Stop,
    Gone,
}

impl Door {
    pub fn new(name: &str, user: &str) -> Result<Door> {
        // Windows itself, and him. Nobody else, not even to look.
        let rule = wide(&format!("D:P(A;;GA;;;SY)(A;;GRGW;;;{user})"));
        let mut descriptor = null_mut();
        if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(rule.as_ptr(), SDDL_REVISION_1, &mut descriptor, null_mut()) } == 0 {
            return Err(format!("\"{user}\" isn't a Windows user"));
        }
        let security = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: descriptor, bInheritHandle: 0 };
        let open = PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED;
        let mode = PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
        let pipe = unsafe { CreateNamedPipeW(wide(name).as_ptr(), open, mode, 1, ANSWER_SIZE as u32, ASK_SIZE as u32, 0, &security) };
        let error = unsafe { GetLastError() };
        unsafe { LocalFree(descriptor) };
        if pipe == INVALID_HANDLE_VALUE {
            return Err(format!("the place to ask couldn't be opened ({error})"));
        }
        Ok(Door { pipe, happened: Event::new() })
    }

    /// Start something on the pipe and wait for it, or for the word to stop.
    fn wait(&self, start: impl FnOnce(*mut OVERLAPPED) -> i32, patience: u32, stop: &Event) -> Waited {
        let mut going = OVERLAPPED { hEvent: self.happened.0, ..Default::default() };
        unsafe {
            ResetEvent(self.happened.0);
            let started = start(&mut going);
            let error = GetLastError();
            if started == 0 && error == ERROR_PIPE_CONNECTED {
                return Waited::Got(0);
            }
            if started == 0 && error != ERROR_IO_PENDING {
                return Waited::Gone;
            }
            let waited = WaitForMultipleObjects(2, [self.happened.0, stop.0].as_ptr(), 0, patience);
            if waited != WAIT_OBJECT_0 {
                CancelIoEx(self.pipe, &going);
            }
            // Windows is still using `going` until this returns.
            let mut got = 0;
            let fine = GetOverlappedResult(self.pipe, &going, &mut got, 1) != 0;
            match waited {
                _ if fine => Waited::Got(got as usize),
                WAIT_OBJECT_0 => Waited::Gone,
                WAIT_TIMEOUT => Waited::TooLong,
                _ => Waited::Stop,
            }
        }
    }

    /// Answer until nobody has asked for `idle`, or it's told to stop.
    pub fn serve(&self, allowed: &Allowed, pc: &mut impl Pc, idle: Duration, stop: &Event) {
        let mut job = Job::default();
        loop {
            match self.wait(|o| unsafe { ConnectNamedPipe(self.pipe, o) }, idle.as_millis() as u32, stop) {
                Waited::TooLong | Waited::Stop => return,
                Waited::Gone => {}
                Waited::Got(_) => {
                    let started = Instant::now();
                    self.one(allowed, pc, &mut job, stop);
                    std::thread::sleep(GAP.saturating_sub(started.elapsed()));
                }
            }
            unsafe { DisconnectNamedPipe(self.pipe) };
        }
    }

    fn one(&self, allowed: &Allowed, pc: &mut impl Pc, job: &mut Job, stop: &Event) {
        // One byte more than a message, so a longer one is seen as wrong and not cut to size.
        let mut message = [0u8; ASK_SIZE + 1];
        let Waited::Got(size) = self.wait(|o| unsafe { ReadFile(self.pipe, message.as_mut_ptr(), message.len() as u32, null_mut(), o) }, PATIENCE, stop) else { return };
        let answer = match (self.caller(), Ask::read(&message[..size])) {
            (Some(p), Some(ask)) if allowed.programs.iter().any(|a| a.eq_ignore_ascii_case(&p)) => job.run(ask, pc),
            (_, None) => Answer::No("that isn't something this can be asked".into()),
            _ => Answer::No("only Desk Control may ask".into()),
        }
        .pack();
        let written = self.wait(|o| unsafe { WriteFile(self.pipe, answer.as_ptr(), answer.len() as u32, null_mut(), o) }, PATIENCE, stop);
        // Hanging up now would lose an answer that hasn't been read, so wait for the caller to say it has it, or to go.
        let heard = matches!(written, Waited::Got(_))
            && matches!(self.wait(|o| unsafe { ReadFile(self.pipe, message.as_mut_ptr(), 1, null_mut(), o) }, PATIENCE, stop), Waited::Got(1))
            && message[0] == GOT_IT;
        if !heard {
            // The caller may think it failed. Then the same colour has to go out when it's asked for again.
            job.forget();
        }
    }

    /// The program on the other end.
    fn caller(&self) -> Option<String> {
        unsafe {
            let mut id = 0;
            if GetNamedPipeClientProcessId(self.pipe, &mut id) == 0 {
                return None;
            }
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
            if process.is_null() {
                return None;
            }
            let (mut path, mut size) = ([0u16; 1024], 1024);
            let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, path.as_mut_ptr(), &mut size);
            CloseHandle(process);
            (ok != 0).then(|| String::from_utf16_lossy(&path[..size as usize]))
        }
    }
}

#[cfg(test)]
#[path = "pipe_tests.rs"]
pub mod tests;
