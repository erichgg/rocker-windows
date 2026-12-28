//! Windows starts this when Desk Control has something to say, and it ends by itself ten seconds after the last word.

use std::ptr::null_mut;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{ERROR_CALL_NOT_IMPLEMENTED, NO_ERROR};
use windows_sys::Win32::System::Services::*;
use windows_sys::core::PWSTR;

use crate::guard::Result;
use crate::pawn::ThisPc;
use crate::pipe::{Allowed, Door, Event, IDLE};
use crate::wide;
use crate::wire::{PIPE, SERVICE};

static ALLOWED: OnceLock<Allowed> = OnceLock::new();
static STOP: OnceLock<Event> = OnceLock::new();

/// Runs until it's idle. Only Windows can start it like this.
pub fn run(allowed: Allowed) -> Result<()> {
    drop(ALLOWED.set(allowed));
    let mut name = wide(SERVICE);
    let table = [SERVICE_TABLE_ENTRYW { lpServiceName: name.as_mut_ptr(), lpServiceProc: Some(main) }, SERVICE_TABLE_ENTRYW::default()];
    match unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } {
        0 => Err("--serve is only for Windows to use, when it starts the service".into()),
        _ => Ok(()),
    }
}

unsafe extern "system" fn control(what: u32, _: u32, _: *mut core::ffi::c_void, _: *mut core::ffi::c_void) -> u32 {
    match what {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => STOP.get().map(Event::set),
        SERVICE_CONTROL_INTERROGATE => None,
        _ => return ERROR_CALL_NOT_IMPLEMENTED,
    };
    NO_ERROR
}

unsafe extern "system" fn main(_: u32, _: *mut PWSTR) {
    let stop = STOP.get_or_init(Event::new);
    let me = unsafe { RegisterServiceCtrlHandlerExW(wide(SERVICE).as_ptr(), Some(control), null_mut()) };
    let tell = |state, failed: bool| unsafe {
        let status = SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: state,
            dwControlsAccepted: if state == SERVICE_RUNNING { SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN } else { 0 },
            dwWin32ExitCode: if failed { 1 } else { 0 },
            ..Default::default()
        };
        SetServiceStatus(me, &status);
    };
    let allowed = ALLOWED.get().expect("run() set it");
    let door = Door::new(PIPE, &allowed.user);
    // Only now, so a caller that sees it running can ask at once.
    tell(SERVICE_RUNNING, false);
    let failed = door.is_err();
    if let Ok(door) = door {
        door.serve(allowed, &mut ThisPc, IDLE, stop);
    }
    tell(SERVICE_STOPPED, failed);
}
