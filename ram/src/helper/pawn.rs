//! PawnIO, through its own device and nothing else: no library of its is loaded here. It takes only modules its author
//! signed, and this takes only the one it was written for.

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

use crate::guard::{Result, Transfer, What, Wires};
use crate::job::{OpenError, Pc};
use crate::{games, wide};

/// SmbusI801.bin, from PawnIO.Modules 0.2.12.
const MODULE: &str = "SmbusI801.bin";
const MODULE_IS: &str = "a0f7d066e7efda28c0e754c1f52dbd8dc280d388ba8575b514a80cb67490530c";

const LOAD: u32 = code(0x821);
const RUN: u32 = code(0x841);

const fn code(function: u32) -> u32 {
    41394 << 16 | function << 2
}

/// What the module calls itself. Its CHAR4_CONST puts the first letter in the lowest byte.
const INTEL: u64 = u32::from_le_bytes(*b"i801") as u64;

/// The lock every hardware tool shares.
const SHARED: &str = r"Global\Access_SMBUS.HTP.Method";

/// Held until this goes, so nobody cuts into a sequence.
struct Lock(HANDLE);

impl Lock {
    fn take(name: &str) -> std::result::Result<Lock, OpenError> {
        let h = unsafe { CreateMutexW(null(), 0, wide(name).as_ptr()) };
        if h.is_null() {
            return Err(OpenError::Failed(format!("the lock hardware tools share couldn't be opened ({})", unsafe { GetLastError() })));
        }
        match unsafe { WaitForSingleObject(h, 2000) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Lock(h)),
            result => {
                let error = unsafe { GetLastError() };
                unsafe { CloseHandle(h) };
                Err(if result == WAIT_TIMEOUT {
                    OpenError::Busy("another hardware tool is using the memory wires".into())
                } else {
                    OpenError::Failed(format!("waiting for the memory wires failed ({error})"))
                })
            }
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

struct Device(HANDLE);

impl Drop for Device {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// The driver is closed first and the lock is let go after, in the order they're written here.
pub struct Pawn {
    device: Device,
    _lock: Lock,
}

fn check_module(module: &[u8]) -> std::result::Result<(), OpenError> {
    if sha256(module) != MODULE_IS {
        return Err(OpenError::Failed(format!("{MODULE} isn't the one this was written for")));
    }
    Ok(())
}

/// Only before a controller is open. Never interpret these codes as retryable on a transfer.
fn opening(what: &str, error: u32) -> OpenError {
    let why = format!("{what} ({error})");
    match error {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND | ERROR_NOT_READY | ERROR_NO_SUCH_DEVICE |
        ERROR_BUSY | ERROR_SHARING_VIOLATION | ERROR_RETRY | ERROR_SEM_TIMEOUT | ERROR_TIMEOUT | ERROR_IO_DEVICE => OpenError::Busy(why),
        ERROR_ACCESS_DENIED => OpenError::Failed("PawnIO only answers an administrator".into()),
        _ => OpenError::Failed(why),
    }
}

impl Pawn {
    fn open() -> std::result::Result<Pawn, OpenError> {
        let folder = std::env::current_exe().map_err(|e| OpenError::Failed(e.to_string()))?;
        let module = std::fs::read(folder.with_file_name(MODULE)).map_err(|e| OpenError::Failed(format!("{MODULE} couldn't be read: {e}")))?;
        check_module(&module)?;
        let lock = Lock::take(SHARED)?;
        let path = wide(r"\\?\GLOBALROOT\Device\PawnIO");
        let h = unsafe { CreateFileW(path.as_ptr(), GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, null_mut()) };
        if h == INVALID_HANDLE_VALUE {
            return Err(opening("PawnIO couldn't be opened", unsafe { GetLastError() }));
        }
        let device = Device(h);
        talk(&device, LOAD, &module, &mut []).map_err(|e| opening("PawnIO wouldn't take the module", e))?;
        Ok(Pawn { device, _lock: lock })
    }

    fn call(&self, name: &str, input: &[u64], out: &mut [u64]) -> std::result::Result<(), u32> {
        let mut message = [0u8; 32].to_vec();
        message[..name.len()].copy_from_slice(name.as_bytes());
        input.iter().for_each(|n| message.extend(n.to_le_bytes()));
        match talk(&self.device, RUN, &message, out)? {
            got if got == out.len() * 8 => Ok(()),
            _ => Err(ERROR_INVALID_DATA),
        }
    }
}

fn talk(device: &Device, code: u32, input: &[u8], out: &mut [u64]) -> std::result::Result<usize, u32> {
    let mut got = 0;
    let size = size_of_val(out) as u32;
    let ok = unsafe { DeviceIoControl(device.0, code, input.as_ptr().cast(), input.len() as u32, out.as_mut_ptr().cast(), size, &mut got, null_mut()) };
    if ok == 0 { Err(unsafe { GetLastError() }) } else { Ok(got as usize) }
}

fn sha256(data: &[u8]) -> String {
    let mut hash = [0u8; 32];
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, null(), 0, data.as_ptr(), data.len() as u32, hash.as_mut_ptr(), 32) };
    if status != 0 { String::new() } else { hash.iter().map(|b| format!("{b:02x}")).collect() }
}

/// The module's own numbers for a message: address, read or write, command, kind, and data.
fn numbers(t: &Transfer) -> Vec<u64> {
    const WRITE: u64 = 0;
    const READ: u64 = 1;
    // The kinds: one byte with no command, one byte, two bytes, and a counted row of them.
    const BYTE: u64 = 1;
    const BYTE_AT: u64 = 2;
    const WORD_AT: u64 = 3;
    const BLOCK: u64 = 5;
    let at = t.address() as u64;
    match t.what() {
        What::Listen => vec![at, READ, 0, BYTE],
        What::Read(command) => vec![at, READ, command as u64, BYTE_AT],
        // The chip wants the high byte first, and the wires send the low one first.
        What::Point(register) => vec![at, WRITE, 0x00, WORD_AT, register.swap_bytes() as u64],
        What::Write(b) => vec![at, WRITE, 0x01, BYTE_AT, b as u64],
        // How many, then the bytes, packed from the low end into five numbers.
        What::WriteThree([r, b, g]) => vec![at, WRITE, 0x03, BLOCK, u64::from_le_bytes([3, r, b, g, 0, 0, 0, 0]), 0, 0, 0, 0],
    }
}

impl Wires for Pawn {
    fn controller(&mut self) -> Result<u32> {
        let mut out = [0; 3];
        self.call("ioctl_identity", &[], &mut out).map_err(|e| format!("the memory wires couldn't be identified ({e})"))?;
        if out[0] != INTEL {
            return Err("PawnIO's module isn't the Intel one".into());
        }
        Ok(out[2] as u32)
    }

    fn identity_is_protected(&mut self) -> Result<bool> {
        let mut out = [0];
        self.call("ioctl_write_protection", &[], &mut out).map_err(|e| format!("SPD Write Disable couldn't be read ({e})"))?;
        Ok(out[0] == 1)
    }

    fn transfer(&mut self, t: Transfer) -> Result<Option<u8>> {
        let reads = matches!(t.what(), What::Listen | What::Read(_));
        let mut out = [0u64; 1];
        match self.call("ioctl_smbus_xfer", &numbers(&t), &mut out[..reads as usize]) {
            Ok(()) => Ok(Some(out[0] as u8)),
            Err(ERROR_NO_SUCH_DEVICE) => Ok(None), // nobody answered
            Err(e) => Err(format!("the wires failed ({e})")),
        }
    }
}

pub struct ThisPc;

impl Pc for ThisPc {
    type Wires = Pawn;

    fn game(&mut self) -> Option<String> {
        games::running()
    }

    fn open(&mut self) -> std::result::Result<Pawn, OpenError> {
        Pawn::open()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Fake;
    use crate::guard::Place;

    #[test]
    fn a_wrong_module_or_refusal_is_final_but_startup_contention_can_wait() {
        assert!(matches!(check_module(b"wrong"), Err(OpenError::Failed(_))));
        for code in [ERROR_ACCESS_DENIED, ERROR_NOT_SUPPORTED, ERROR_INVALID_DATA] {
            assert!(matches!(opening("load", code), OpenError::Failed(_)));
        }
        for code in [ERROR_FILE_NOT_FOUND, ERROR_BUSY, ERROR_RETRY, ERROR_NOT_READY, ERROR_IO_DEVICE] {
            assert!(matches!(opening("load", code), OpenError::Busy(_)));
        }
    }

    #[test]
    fn the_numbers_are_the_modules_own() {
        assert_eq!((LOAD, RUN), (0xA1B2_2084, 0xA1B2_2104));
        // 'i' | '8' << 8 | '0' << 16 | '1' << 24. The first look at the real sticks, 28 December 2026, stopped on this.
        assert_eq!(INTEL, 0x3130_3869);
        assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    /// Rule 3, on a lock of the test's own.
    #[test]
    fn rule_3_nobody_else_gets_in_while_the_lock_is_held() {
        assert_eq!(SHARED, r"Global\Access_SMBUS.HTP.Method");
        let name = format!(r"Local\desk-ram-test-{}", std::process::id());
        let mine = Lock::take(&name).unwrap();
        let other = name.clone();
        assert!(std::thread::spawn(move || matches!(Lock::take(&other), Err(OpenError::Busy(_)))).join().unwrap());
        drop(mine);
        assert!(std::thread::spawn(move || Lock::take(&name).is_ok()).join().unwrap());
    }

    #[test]
    fn messages_are_packed_the_way_the_module_reads_them() {
        let fake = Fake::at([0x71, 0x73]);
        let mut g = fake.guard();
        assert!(g.is_light_chip(Place::Second).unwrap());
        g.check_name(Place::Second).unwrap();
        fake.0.borrow_mut().raw.clear();
        g.write(Place::Second, crate::guard::APPLY, &[1]).unwrap();
        g.write(Place::Second, crate::guard::COLOURS, &[0x11, 0x22, 0x33]).unwrap();
        g.anyone_at(Place::Start).unwrap();
        let sent: Vec<_> = fake.0.borrow().raw.iter().map(numbers).collect();
        assert_eq!(sent[0], [0x73, 0, 0, 3, 0xA080]);
        assert_eq!(sent[1], [0x73, 0, 1, 2, 1]);
        assert_eq!(sent[2], [0x73, 0, 0, 3, 0x0081]);
        assert_eq!(sent[3], [0x73, 0, 3, 5, 0x3322_1103, 0, 0, 0, 0]);
        assert_eq!(sent[4], [0x77, 1, 0, 1]);
    }
}
