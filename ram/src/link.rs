//! Asking the helper. Windows starts it when it isn't running, which takes a moment, and it ends by itself.

use std::ptr::{null, null_mut};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Pipes::{PIPE_READMODE_MESSAGE, SetNamedPipeHandleState};
use windows_sys::Win32::System::Services::*;

use crate::{Trouble, games};
use crate::wire::{ANSWER_SIZE, Answer, Ask, GOT_IT, PIPE, SERVICE};

/// The way to whatever holds the lights.
pub trait Link: Send {
    fn ask(&self, ask: &Ask) -> Result<Answer, Trouble>;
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

fn write_failure(error: u32, written: u32) -> Option<Result<Answer, String>> {
    // The idle helper can close between connecting and writing the first byte.
    if written == 0 && matches!(error, ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED) {
        return None;
    }
    Some(Err(format!("Rocker can’t reach the memory lights ({error})")))
}

#[test]
fn only_a_closed_pipe_before_the_first_byte_can_retry_a_failed_write() {
    for error in [ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_NOT_CONNECTED] {
        assert_eq!(write_failure(error, 0), None);
        assert!(matches!(write_failure(error, 1), Some(Err(_))));
    }
    assert!(matches!(write_failure(ERROR_ACCESS_DENIED, 0), Some(Err(_))));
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
                e => Some(Err(format!("Rocker can’t reach the memory lights ({e})"))),
            };
        }
        let mode = PIPE_READMODE_MESSAGE;
        SetNamedPipeHandleState(h, &mode, null(), null());
        let (message, mut got) = (ask.pack(), 0);
        let mut answer = [0u8; ANSWER_SIZE];
        if WriteFile(h, message.as_ptr(), message.len() as u32, &mut got, null_mut()) == 0 {
            let error = GetLastError();
            CloseHandle(h);
            return write_failure(error, got);
        }
        if got as usize != message.len() {
            CloseHandle(h);
            return Some(Err("Memory lights got an incomplete message".into()));
        }
        // Once sent, a lost reply can mean the move succeeded. Never replay it.
        let ok = ReadFile(h, answer.as_mut_ptr(), answer.len() as u32, &mut got, null_mut()) != 0;
        let error = GetLastError();
        let answer = if ok { Answer::read(&answer[..got as usize]).ok_or("Memory lights sent an unexpected reply".into()) } else { Err(format!("Memory lights didn’t respond ({error})")) };
        if answer.is_ok() {
            // Until it hears this, the helper takes its answer for lost, and sends the same colour again when it's asked to.
            WriteFile(h, &GOT_IT, 1, &mut got, null_mut());
        }
        CloseHandle(h);
        Some(answer)
    }
}

impl Link for Service {
    fn ask(&self, ask: &Ask) -> Result<Answer, Trouble> {
        // The helper looks too. This way nothing with rights even starts beside a game.
        if let Some(game) = games::running() {
            return Ok(Answer::Game(game));
        }
        let start = Instant::now();
        while start.elapsed() < PATIENCE {
            if let Some(done) = once(PIPE, ask) {
                return done.map_err(Trouble::Failed);
            }
            let error = with_service(SERVICE_START, |s| unsafe { if StartServiceW(s, 0, null()) != 0 { 0 } else { GetLastError() } });
            match error {
                None => return Err(Trouble::Failed("Memory lights aren’t installed".into())),
                // Started, or still starting or ending from last time.
                Some(0 | ERROR_SERVICE_ALREADY_RUNNING) => {}
                Some(e) => return Err(Trouble::Failed(format!("Windows couldn’t start the memory lights ({e})"))),
            }
            sleep(Duration::from_millis(15));
        }
        Err(Trouble::Busy("Memory lights took too long to start".into()))
    }

    fn there(&self) -> bool {
        with_service(SERVICE_QUERY_STATUS, |_| ()).is_some()
    }
}
