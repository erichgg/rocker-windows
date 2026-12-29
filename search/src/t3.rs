//! His T3 Code projects, from T3's own list, and the link that opens the newest chat in one.
//!
//! T3 has no link for a project itself, only for a chat, so that's the closest there is. The list is read through
//! the SQLite that comes with Windows, read-only. How T3 lays it out isn't documented and may change, and then
//! there are simply no T3 projects in the results, and the log says so.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{s, w};

#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub id: String,
    pub name: String,
    /// Opens its newest chat. Empty when it has none, and then T3 Code itself is opened.
    pub link: String,
}

const ASK: &CStr = c"SELECT p.project_id, p.title, (SELECT t.thread_id FROM orchestration_v2_projection_threads t
    WHERE t.project_id = p.project_id AND t.deleted_at IS NULL AND t.archived_at IS NULL
    AND (CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.lineage.parentThreadId') END) IS NULL
    ORDER BY t.updated_at DESC LIMIT 1)
    FROM projection_projects p WHERE p.deleted_at IS NULL AND p.archived_at IS NULL";

type Db = *mut c_void;
type OpenFn = unsafe extern "C" fn(*const c_char, *mut Db, c_int, *const c_char) -> c_int;
type PrepareFn = unsafe extern "C" fn(Db, *const c_char, c_int, *mut Db, *mut *const c_char) -> c_int;
type TextFn = unsafe extern "C" fn(Db, c_int) -> *const c_char;
type OneFn = unsafe extern "C" fn(Db) -> c_int;
type WaitFn = unsafe extern "C" fn(Db, c_int) -> c_int;
type BytesFn = unsafe extern "C" fn(Db, c_int) -> c_int;
type TickFn = unsafe extern "C" fn(*mut c_void) -> c_int;
type TicksFn = unsafe extern "C" fn(Db, c_int, Option<TickFn>, *mut c_void);

/// The longest one question may take. A changed layout can lose the index it counts on.
const MOST: Duration = Duration::from_secs(2);

/// SQLite stops when this isn't 0. `end` is when it has to.
unsafe extern "C" fn late(end: *mut c_void) -> c_int {
    // SAFETY: `rows` passes its own Instant, and closes the database before that goes.
    (Instant::now() >= unsafe { *end.cast::<Instant>() }) as c_int
}

struct Library(HMODULE);

impl Drop for Library {
    fn drop(&mut self) {
        unsafe { FreeLibrary(self.0).ok() };
    }
}

/// `folder` is T3's own data folder. None when T3 isn't here.
pub fn projects(folder: &Path) -> Option<Result<Vec<Project>, String>> {
    let file = folder.join("statev2.sqlite");
    if !file.exists() {
        return None;
    }
    let place = std::fs::read_to_string(folder.join("environment-id")).unwrap_or_default();
    Some(read(&file, place.trim()))
}

fn read(file: &Path, place: &str) -> Result<Vec<Project>, String> {
    let link = |chat: String| format!("t3code://threads/{place}/{chat}");
    Ok(rows(file, ASK)?.into_iter().filter_map(|row| {
        let mut row = row.into_iter();
        // Nothing T3 writes has a zero byte in it. A row with one isn't what it seems.
        if row.as_slice().iter().flatten().any(|v| v.contains('\0')) {
            return None;
        }
        let id = row.next().flatten().filter(|id| !id.is_empty())?;
        let name = row.next().flatten().filter(|n| !n.is_empty())?;
        let chat = row.next().flatten().filter(|_| !place.is_empty());
        Some(Project { id, name, link: chat.map_or_else(String::new, link) })
    }).collect())
}

/// Every row `ask` finds in a database that's only read, each value as text, whole, even past a zero byte. It waits a third of a
/// second for a busy one, and gives up on an answer that takes two.
pub fn rows(file: &Path, ask: &CStr) -> Result<Vec<Vec<Option<String>>>, String> {
    rows_within(file, ask, MOST)
}

/// The same, for one nobody is waiting for.
pub fn rows_within(file: &Path, ask: &CStr, most: Duration) -> Result<Vec<Vec<Option<String>>>, String> {
    let path = CString::new(file.to_string_lossy().as_bytes()).map_err(|_| "its path can't be used")?;
    unsafe {
        let library = LoadLibraryExW(w!("winsqlite3.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32);
        let library = Library(library.map_err(|e| e.message())?);
        // The names and shapes are SQLite's own public ones.
        macro_rules! find {
            ($name:literal as $kind:ty) => {{
                let f = GetProcAddress(library.0, s!($name)).ok_or("Windows' SQLite is different now")?;
                std::mem::transmute::<unsafe extern "system" fn() -> isize, $kind>(f)
            }};
        }
        let open = find!("sqlite3_open_v2" as OpenFn);
        let wait = find!("sqlite3_busy_timeout" as WaitFn);
        let prepare = find!("sqlite3_prepare_v2" as PrepareFn);
        let step = find!("sqlite3_step" as OneFn);
        let columns = find!("sqlite3_column_count" as OneFn);
        let text = find!("sqlite3_column_text" as TextFn);
        let bytes = find!("sqlite3_column_bytes" as BytesFn);
        let ticks = find!("sqlite3_progress_handler" as TicksFn);
        let finish = find!("sqlite3_finalize" as OneFn);
        let close = find!("sqlite3_close_v2" as OneFn);
        const READ_ONLY: c_int = 1;
        const ROW: c_int = 100;
        const DONE: c_int = 101;
        let end = Instant::now() + most;
        let (mut db, mut out) = (null_mut(), Vec::new());
        let mut code = open(path.as_ptr(), &mut db, READ_ONLY, null());
        if code == 0 {
            wait(db, 300);
            ticks(db, 10_000, Some(late), (&raw const end).cast_mut().cast());
            let mut asked = null_mut();
            code = prepare(db, ask.as_ptr(), -1, &mut asked, null_mut());
            if code == 0 {
                code = step(asked);
                while code == ROW {
                    out.push((0..columns(asked)).map(|i| {
                        let p = text(asked, i);
                        // The length is asked for after the text, as SQLite says to.
                        (!p.is_null()).then(|| String::from_utf8_lossy(std::slice::from_raw_parts(p.cast(), bytes(asked, i) as usize)).into_owned())
                    }).collect());
                    code = step(asked);
                }
                finish(asked);
            }
        }
        close(db);
        if code == DONE { Ok(out) } else { Err(format!("SQLite error {code}")) }
    }
}
