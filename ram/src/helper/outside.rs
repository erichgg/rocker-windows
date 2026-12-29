//! Keeps other programs' code out of this one, because this one has administrator rights.
//!
//! Windows lets a program put its own library inside others: through hooks on every window, the old kind of input methods, a list
//! in the registry (AppInit), and add-ons to its network code (Winsock). Those are its extension points, and this shuts them for
//! good, for as long as this runs. System Informer does the same (MIT, SystemInformer/main.c).
//!
//! What it doesn't do: a library Windows had already loaded before main() stays, a hook on one thread still works, and a program
//! that's an administrator itself can still get in another way. As a service nobody sees the warning when Windows says no.

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessMitigationPolicy, ProcessExtensionPointDisablePolicy, SetProcessMitigationPolicy};

/// PROCESS_MITIGATION_EXTENSION_POINT_DISABLE_POLICY is one number, and this is its only bit, DisableExtensionPoints.
static SHUT: u32 = 1;

/// Decision (29 December 2026): when Windows says no, the helper says so and carries on. It's then as open as it was before this
/// was written, and ending would take away the lights on his memory. Every Windows this runs on has it, and a program without
/// administrator rights has no way to make it fail.
pub fn shut() -> Result<(), String> {
    // SAFETY: Windows reads one u32, and one is what it's handed.
    let done = unsafe { SetProcessMitigationPolicy(ProcessExtensionPointDisablePolicy, (&raw const SHUT).cast(), size_of::<u32>()) };
    // Straight after, or it's some other call's.
    let code = unsafe { GetLastError() };
    // It's asked again rather than believed.
    match (is_shut(), done != 0) {
        (Ok(true), _) => Ok(()),
        (Ok(false), true) => Err("Windows said other programs' code is kept out, and it isn't".into()),
        (Ok(false), false) => Err(format!("other programs' code couldn't be kept out ({code})")),
        (Err(read), true) => Err(format!("Windows said other programs' code is kept out, and wouldn't confirm it ({read})")),
        (Err(read), false) => Err(format!("other programs' code couldn't be kept out ({code}), and Windows wouldn't say how it is now ({read})")),
    }
}

/// Or Windows' error, when it won't say.
fn is_shut() -> Result<bool, u32> {
    let mut now = 0u32;
    // SAFETY: Windows writes one u32, and one is what it's handed.
    let read = unsafe { GetProcessMitigationPolicy(GetCurrentProcess(), ProcessExtensionPointDisablePolicy, (&raw mut now).cast(), size_of::<u32>()) };
    // SAFETY: it only reads this thread's last error, straight after the call it's about.
    if read == 0 { Err(unsafe { GetLastError() }) } else { Ok(now & SHUT != 0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn once_shut_it_stays_shut() {
        // It can't be opened again, so it's done in a program of its own and the other tests keep theirs. A PC can also have it shut
        // for every program already.
        if !crate::tests::alone("outside::tests::once_shut_it_stays_shut", false) {
            return;
        }
        assert_eq!(shut(), Ok(()));
        assert_eq!(is_shut(), Ok(true));
        assert_eq!(shut(), Ok(()), "a second time is fine");
        // Nothing can open it again, this program included.
        let open = 0u32;
        // SAFETY: as in shut().
        unsafe { SetProcessMitigationPolicy(ProcessExtensionPointDisablePolicy, (&raw const open).cast(), size_of::<u32>()) };
        assert_eq!(is_shut(), Ok(true));
        // The lights are asked for and answered as before.
        crate::pipe::tests::a_colour_goes_through("shut");
        crate::tests::finished();
    }
}
