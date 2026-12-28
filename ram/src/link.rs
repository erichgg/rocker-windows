//! Asking the helper. Windows starts it when it isn't running, which takes a moment, and it ends by itself.

use std::ptr::{null, null_mut};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Pipes::{PIPE_READMODE_MESSAGE, SetNamedPipeHandleState};
use windows_sys::Win32::System::Services::*;

use crate::games;
use crate::wire::{ANSWER_SIZE, Answer, Ask, PIPE, SERVICE};

/// The way to whatever holds the lights.
pub trait Link: Send {
    fn ask(&self, ask: &Ask) -> Result<Answer, String>;
    /// Whether it's been installed on this PC.
    fn there(&self) -> bool;
}

/// The real one.
pub struct Service;

const PATIENCE: Duration = Duration::from_secs(5);

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Do something with the service, asking Windows for no more than this.
fn with_service<T>(rights: u32, job: impl FnOnce(SC_HANDLE) -> T) -> Option<T> {
    unsafe {
        let manager = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if manager.is_null() {
            return None;
        }
        let service = OpenServiceW(manager, wide(SERVICE).as_ptr(), rights);
        let done = (!service.is_null()).then(|| {
            let done = job(service);
            CloseServiceHandle(service);
            done
        });
        CloseServiceHandle(manager);
        done
    }
}

/// One question over one connection. None when nobody is listening yet.
pub fn once(pipe: &str, ask: &Ask) -> Option<Result<Answer, String>> {
    unsafe {
        // The helper may know who asks, and nothing more: it can't act as him.
        let how = SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION;
        let h = CreateFileW(wide(pipe).as_ptr(), GENERIC_READ | GENERIC_WRITE, 0, null(), OPEN_EXISTING, how, null_mut());
        if h == INVALID_HANDLE_VALUE {
            return match GetLastError() {
                ERROR_FILE_NOT_FOUND | ERROR_PIPE_BUSY => None,
                e => Some(Err(format!("the memory lights' helper won't talk to this program ({e})"))),
            };
        }
        let mode = PIPE_READMODE_MESSAGE;
        SetNamedPipeHandleState(h, &mode, null(), null());
        let (message, mut got) = (ask.pack(), 0);
        let mut answer = [0u8; ANSWER_SIZE];
        let ok = WriteFile(h, message.as_ptr(), message.len() as u32, &mut got, null_mut()) != 0
            && ReadFile(h, answer.as_mut_ptr(), answer.len() as u32, &mut got, null_mut()) != 0;
        let error = GetLastError();
        CloseHandle(h);
        // It was just ending, so ask the next one.
        if !ok && matches!(error, ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED | ERROR_NO_DATA) {
            return None;
        }
        Some(if ok { Answer::read(&answer[..got as usize]).ok_or("the helper's answer made no sense".into()) } else { Err(format!("the helper didn't answer ({error})")) })
    }
}

impl Link for Service {
    fn ask(&self, ask: &Ask) -> Result<Answer, String> {
        // The helper looks too. This way nothing with rights even starts beside a game.
        if let Some(game) = games::running() {
            return Ok(Answer::Game(game));
        }
        let start = Instant::now();
        while start.elapsed() < PATIENCE {
            if let Some(done) = once(PIPE, ask) {
                return done;
            }
            let error = with_service(SERVICE_START, |s| unsafe { if StartServiceW(s, 0, null()) != 0 { 0 } else { GetLastError() } });
            match error {
                None => return Err("the memory lights' helper isn't installed".into()),
                // Started, or still starting or ending from last time.
                Some(0 | ERROR_SERVICE_ALREADY_RUNNING) => {}
                Some(e) => return Err(format!("Windows couldn't start the memory lights' helper ({e})")),
            }
            sleep(Duration::from_millis(15));
        }
        Err("the memory lights' helper didn't start in time".into())
    }

    fn there(&self) -> bool {
        with_service(SERVICE_QUERY_STATUS, |_| ()).is_some()
    }
}
