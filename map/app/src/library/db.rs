//! Reads `knowledge.db` through the SQLite that comes with Windows. It opens read only, and never stays open: the file
//! is swapped for a newer one while the app runs, and Windows won't swap a file somebody holds.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::ptr::{null, null_mut};

#[link(name = "winsqlite3", kind = "raw-dylib")]
unsafe extern "C" {
    fn sqlite3_open_v2(name: *const c_char, db: *mut *mut c_void, flags: c_int, vfs: *const c_char) -> c_int;
    fn sqlite3_close_v2(db: *mut c_void) -> c_int;
    fn sqlite3_busy_timeout(db: *mut c_void, ms: c_int) -> c_int;
    fn sqlite3_errmsg(db: *mut c_void) -> *const c_char;
    fn sqlite3_prepare_v2(db: *mut c_void, sql: *const c_char, n: c_int, s: *mut *mut c_void, tail: *mut *const c_char) -> c_int;
    fn sqlite3_bind_int64(s: *mut c_void, i: c_int, v: i64) -> c_int;
    fn sqlite3_bind_text(s: *mut c_void, i: c_int, v: *const c_char, n: c_int, free: isize) -> c_int;
    fn sqlite3_step(s: *mut c_void) -> c_int;
    fn sqlite3_finalize(s: *mut c_void) -> c_int;
    fn sqlite3_column_int64(s: *mut c_void, i: c_int) -> i64;
    fn sqlite3_column_text(s: *mut c_void, i: c_int) -> *const c_char;
    fn sqlite3_column_bytes(s: *mut c_void, i: c_int) -> c_int;
}

/// What a `?` stands for.
pub enum Put<'a> { N(i64), S(&'a str) }

pub struct Db(*mut c_void);
impl Drop for Db { fn drop(&mut self) { // SAFETY: opened by `open`, and every statement on it is already finished.
    unsafe { sqlite3_close_v2(self.0); } } }

/// One row, for as long as the callback runs.
pub struct Row(*mut c_void);
impl Row {
    pub fn n(&self, i: i32) -> i64 { // SAFETY: a column of the statement that's stepping. A missing one reads as 0.
        unsafe { sqlite3_column_int64(self.0, i) } }
    pub fn s(&self, i: i32) -> &str {
        // SAFETY: the text stays until the next step or read of this column as another type, and the row doesn't outlive the step.
        unsafe {
            let p = sqlite3_column_text(self.0, i);
            if p.is_null() { return "" }
            std::str::from_utf8(std::slice::from_raw_parts(p.cast(), sqlite3_column_bytes(self.0, i) as usize)).unwrap_or("")
        }
    }
}

impl Db {
    pub fn open(p: &Path) -> Result<Db, String> {
        // The same slashes and no long-path mark: SQLite takes neither well.
        let name = CString::new(p.to_string_lossy().as_bytes()).map_err(|_| "its name can't be read".to_owned())?;
        let mut db = null_mut();
        // SAFETY: valid strings, and 1 is read only.
        unsafe {
            let r = sqlite3_open_v2(name.as_ptr(), &mut db, 1, null());
            let db = Db(db);
            if r != 0 { return Err(db.why()) }
            sqlite3_busy_timeout(db.0, 400);
            Ok(db)
        }
    }

    /// Makes a small file for a test.
    #[cfg(test)]
    pub fn make(p: &Path, sql: &str) {
        let name = CString::new(p.to_string_lossy().as_bytes()).unwrap();
        let mut db = null_mut();
        // SAFETY: a valid string, and 6 is to write and to create.
        let db = unsafe { let r = sqlite3_open_v2(name.as_ptr(), &mut db, 6, null()); assert_eq!(r, 0); Db(db) };
        for s in sql.split(';').filter(|s| !s.trim().is_empty()) { db.each(s, &[], |_| {}).unwrap() }
    }

    /// Keeps everybody else from reading a file, for as long as this is held.
    #[cfg(test)]
    pub fn lock(p: &Path) -> Db {
        let name = CString::new(p.to_string_lossy().as_bytes()).unwrap();
        let mut db = null_mut();
        // SAFETY: a valid string, and 2 is to read and write.
        let db = unsafe { let r = sqlite3_open_v2(name.as_ptr(), &mut db, 2, null()); assert_eq!(r, 0); Db(db) };
        db.each("begin exclusive", &[], |_| {}).unwrap();
        db
    }

    fn why(&self) -> String {
        if self.0.is_null() { return "it didn't open".into() }
        // SAFETY: SQLite keeps this text until the next call on the same file.
        unsafe { CStr::from_ptr(sqlite3_errmsg(self.0)) }.to_string_lossy().into_owned()
    }

    pub fn each(&self, sql: &str, with: &[Put], mut f: impl FnMut(&Row)) -> Result<(), String> {
        let c = CString::new(sql).map_err(|e| e.to_string())?;
        let mut s = null_mut();
        // SAFETY: the statement is finished on every way out, and bound text outlives it (0 means it isn't copied or freed).
        unsafe {
            if sqlite3_prepare_v2(self.0, c.as_ptr(), -1, &mut s, null_mut()) != 0 { return Err(self.why()) }
            for (i, p) in with.iter().enumerate() {
                match p { Put::N(v) => sqlite3_bind_int64(s, i as i32 + 1, *v), Put::S(v) => sqlite3_bind_text(s, i as i32 + 1, v.as_ptr().cast(), v.len() as i32, 0) };
            }
            loop {
                match sqlite3_step(s) {
                    100 => f(&Row(s)),
                    101 => { sqlite3_finalize(s); return Ok(()) }
                    _ => { let e = self.why(); sqlite3_finalize(s); return Err(e) }
                }
            }
        }
    }
}
