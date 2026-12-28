//! A plain text log next to the settings, so a failure can be traced later. Never sent anywhere.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use windows_sys::Win32::System::SystemInformation::GetLocalTime;

const MAX_BYTES: u64 = 512 * 1024;

pub struct Log {
    path: PathBuf,
}

impl Log {
    pub fn new(home: &Path) -> Log {
        let path = home.join("desk.log");
        if fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES) {
            let _ = fs::rename(&path, home.join("desk.old.log"));
        }
        Log { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Now, as part of a file name that sorts by date.
    pub fn stamp() -> String {
        let mut t = unsafe { std::mem::zeroed() };
        unsafe { GetLocalTime(&mut t) };
        format!("{}-{:02}-{:02}-{:02}{:02}{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
    }

    /// A log that can't be written mustn't stop the lights from working, so errors are dropped here.
    pub fn line(&self, text: &str) {
        let mut t = unsafe { std::mem::zeroed() };
        unsafe { GetLocalTime(&mut t) };
        let line = format!(
            "{}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} [{}] {text}\n",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds, std::process::id()
        );
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&self.path) {
            let _ = f.write_all(line.as_bytes());
        }
    }
}
