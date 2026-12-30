//! Interim Windows reader for the independent run. No Rocker code imported yet.
use super::*;
use serde::Deserialize;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr::{null, null_mut};

#[derive(Deserialize)]
pub(super) struct Jobs {
    pub version: u32,
    pub at: Option<u64>,
    pub jobs: Vec<Job>,
    pub pc: Metrics,
    pub quiet: Vec<Quiet>,
}
#[derive(Deserialize)]
pub(super) struct Job {
    pub id: String,
    pub state: Option<String>,
    pub name: Option<String>,
    pub why: Option<String>,
    pub asked_gb: Option<f64>,
    pub project: Option<String>,
    pub chat: Option<Chat>,
    pub paused: Option<bool>,
    pub place: Option<u32>,
    pub ram_gb: Option<f64>,
}
#[derive(Deserialize)]
pub(super) struct Chat {
    pub id: Option<String>,
}
#[derive(Deserialize)]
pub(super) struct Quiet {
    pub start: f64,
    pub end: f64,
    pub project: Option<String>,
}
#[derive(Deserialize)]
pub(super) struct Metrics {
    pub cpu_pct: Option<f64>,
    pub ram_total_gb: Option<f64>,
    pub ram_free_gb: Option<f64>,
    pub gpu_util_pct: Option<f64>,
    pub vram_total_gb: Option<f64>,
    pub vram_used_gb: Option<f64>,
}
impl Jobs {
    pub(super) fn read(data: &str) -> Option<Self> {
        let j: Self = serde_json::from_str(data).ok()?;
        (j.version == 1).then_some(j)
    }
}
pub(super) fn skip(name: &str) -> bool {
    matches!(
        name,
        "build" | "target" | "dist" | "node_modules" | "venv" | "__pycache__"
    )
}
/// Pictures this PC can show small.
pub(super) fn image(s: &str) -> bool {
    matches!(
        s.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "avif"
    )
}
pub(super) fn picture(s: &str) -> bool {
    matches!(
        s.rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "heic"
            | "raw"
            | "avif"
            | "tiff"
            | "gif"
            | "webp"
            | "bmp"
            | "svg"
            | "ico"
            | "mp4"
            | "mov"
            | "mkv"
    )
}
pub(super) fn names(_: &mut Batch, _: &Path) -> Read<()> {
    Err("Awaiting installed Rocker reader".into())
}

type Results = Vec<Vec<Option<String>>>;
type Callback =
    unsafe extern "C" fn(*mut c_void, c_int, *mut *mut c_char, *mut *mut c_char) -> c_int;
#[link(name = "winsqlite3", kind = "raw-dylib")]
unsafe extern "C" {
    fn sqlite3_open_v2(
        name: *const c_char,
        db: *mut *mut c_void,
        flags: c_int,
        vfs: *const c_char,
    ) -> c_int;
    fn sqlite3_exec(
        db: *mut c_void,
        sql: *const c_char,
        cb: Option<Callback>,
        data: *mut c_void,
        err: *mut *mut c_char,
    ) -> c_int;
    fn sqlite3_close_v2(db: *mut c_void) -> c_int;
    fn sqlite3_busy_timeout(db: *mut c_void, ms: c_int) -> c_int;
    fn sqlite3_db_status(
        db: *mut c_void,
        op: c_int,
        current: *mut c_int,
        high: *mut c_int,
        reset: c_int,
    ) -> c_int;
}
unsafe extern "C" fn receive(
    data: *mut c_void,
    n: c_int,
    values: *mut *mut c_char,
    _: *mut *mut c_char,
) -> c_int {
    // SAFETY: sqlite3_exec supplies n valid pointers for this callback and returns synchronously.
    unsafe {
        let result = &mut *data.cast::<Results>();
        let mut row = Vec::with_capacity(n as usize);
        for v in std::slice::from_raw_parts(values, n as usize) {
            row.push((!v.is_null()).then(|| CStr::from_ptr(*v).to_string_lossy().into_owned()));
        }
        result.push(row);
    }
    0
}
// A private page cache per source. SQLite validates WAL changes on each new
// statement. No statements or read locks survive rows(), and no transaction survives its Moment.
pub(super) struct Reader {
    db: *mut c_void,
    identity: u64,
}
// There is one owner and it is moved between scoped workers, never shared.
unsafe impl Send for Reader {}
impl Drop for Reader {
    fn drop(&mut self) {
        unsafe {
            sqlite3_close_v2(self.db);
        }
    }
}
pub(super) fn cached(b: &mut Batch, path: &Path, sql: &CStr) -> Read<Results> {
    let id = system::identity(path)?;
    query(&mut b.reader, path, sql, id, pages(&b.id))
}
fn pages(id: &str) -> &'static CStr {
    match id {
        "t3" => c"PRAGMA cache_size=-24576;",
        "codex" => c"PRAGMA cache_size=-32768;",
        "claude" => c"PRAGMA cache_size=-10240;",
        _ => c"PRAGMA cache_size=-4096;",
    }
}
/// Several queries that all see the same moment of a database, whatever is written while they run. With a write-ahead log,
/// which T3 keeps, its writes never wait for this. Without one, they would for as long as the moment lasts. So then each
/// query sees its own moment, and nothing is held between them.
/// It holds the connection for as long as it lasts. A read that stops halfway, by an error or a crash, drops this, which
/// closes the connection, and SQLite ends the moment with it. Only a whole read gives the connection back.
pub(super) struct Moment<'a> {
    reader: Option<Reader>,
    path: &'a Path,
    identity: u64,
    cache: &'static CStr,
    one: bool,
}
impl<'a> Moment<'a> {
    /// `identity` is the file the caller's history is of.
    pub(super) fn begin(b: &mut Batch, path: &'a Path, identity: u64) -> Read<Self> {
        let mut m = Self { reader: b.reader.take(), path, identity, cache: pages(&b.id), one: false };
        m.one = m.rows(c"PRAGMA journal_mode")?.first().and_then(|r| r[0].as_deref()) == Some("wal");
        if m.one { m.rows(c"BEGIN")?; }
        Ok(m)
    }
    pub(super) fn rows(&mut self, sql: &CStr) -> Read<Results> {
        query(&mut self.reader, self.path, sql, self.identity, self.cache)
    }
    pub(super) fn end(mut self, b: &mut Batch) -> Read<()> {
        if self.one { self.rows(c"COMMIT")?; }
        // Windows won't swap a file that SQLite has open, but it could have been swapped just before it was opened.
        if system::identity(self.path)? != self.identity {
            return Err("database replaced during the read".into());
        }
        b.reader = self.reader.take();
        Ok(())
    }
}
/// What a test does just before each query, on its own thread.
#[cfg(test)]
thread_local! { pub(super) static BEFORE: std::cell::RefCell<Option<Box<dyn FnMut(&CStr)>>> = const { std::cell::RefCell::new(None) }; }
pub(super) fn rows(path: &Path, sql: &CStr) -> Read<Results> {
    query(&mut None, path, sql, 0, c"PRAGMA cache_size=-2048;")
}
/// What T3 itself can do with its records, for a test.
#[cfg(test)]
pub(super) fn rows_to_write(path: &Path, sql: &CStr) -> Read<Results> {
    let p = CString::new(path.to_string_lossy().as_bytes()).map_err(|_| INVALID)?;
    let mut db = null_mut();
    // SAFETY: as in query(). Flag 2 is SQLITE_OPEN_READWRITE.
    let status = unsafe { sqlite3_open_v2(p.as_ptr(), &mut db, 2, null()) };
    let mut reader = Some(Reader { db, identity: 1 });
    if status != 0 { return Err(format!("SQLite error {status}")) }
    query(&mut reader, path, sql, 1, c"")
}
fn query(
    reader: &mut Option<Reader>,
    path: &Path,
    sql: &CStr,
    identity: u64,
    cache: &CStr,
) -> Read<Results> {
    #[cfg(test)]
    BEFORE.with_borrow_mut(|f| if let Some(f) = f { f(sql) });
    let p = CString::new(path.to_string_lossy().as_bytes()).map_err(|_| INVALID)?;
    let mut db = null_mut();
    let mut out = Results::new();
    // SAFETY: All pointers are valid across the synchronous call. Flag 1 is SQLITE_OPEN_READONLY.
    unsafe {
        if reader.as_ref().is_none_or(|r| r.identity != identity) {
            let status = sqlite3_open_v2(p.as_ptr(), &mut db, 1, null());
            if status != 0 {
                if !db.is_null() {
                    sqlite3_close_v2(db);
                }
                return Err(format!("SQLite error {status}"));
            }
            sqlite3_busy_timeout(db, 100);
            *reader = Some(Reader { db, identity });
            sqlite3_exec(db, cache.as_ptr(), None, null_mut(), null_mut());
        }
        let status = sqlite3_exec(
            reader.as_ref().unwrap().db,
            sql.as_ptr(),
            Some(receive),
            (&raw mut out).cast(),
            null_mut(),
        );
        if std::env::var_os("PC_MAP_TIMING").is_some() {
            let mut misses = 0;
            let mut high = 0;
            sqlite3_db_status(reader.as_ref().unwrap().db, 8, &mut misses, &mut high, 1);
            eprintln!(
                "{} SQLite page misses {misses}",
                path.file_stem().unwrap_or_default().to_string_lossy()
            );
        }
        if status == 0 {
            Ok(out)
        } else {
            Err(format!("SQLite error {status}"))
        }
    }
}
