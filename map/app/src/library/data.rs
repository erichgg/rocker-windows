//! The Library catalogue, from local documents or an explicitly selected compatible index.
//! A use counts only when the record is sure of it. The ones that aren't are kept apart, and never added in.

use super::db::{Db, Put};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const KINDS: [(&str, &str, &str); 7] = [("research", "Research", "report"), ("rule", "Rules", "rule"), ("memory", "Memory", "memory note"), ("skill", "Skills", "skill"), ("tool", "Tools", "tool"), ("project page", "Project pages", "project page"), ("decision", "Decisions", "decision")];
pub const STATES: [(&str, &str); 4] = [("in use", "In use"), ("to decide", "To decide"), ("waiting", "Waiting"), ("turned down", "Turned down")];
/// How a piece came in front of a chat, in the order of the counts in `Tally`.
pub const HOWS: [&str; WAYS] = ["opened", "search result", "shown by a hook", "loaded at start", "run"];
pub const WAYS: usize = 5;
pub const OPENED: usize = 0;
pub const LOADED: usize = 3;
/// A tool or a skill that was really started.
pub const RAN: usize = 4;
/// Today, the last seven days, and since the records start.
pub const SPANS: usize = 3;

#[derive(Default, Clone)]
pub struct Tally {
    pub n: [[u32; SPANS]; WAYS],
    /// Different chats that opened or ran it, and that had it loaded when they started.
    pub chats: [u32; SPANS],
    pub starts: [u32; SPANS],
    pub last: [i64; WAYS],
    pub unsure: u32,
    /// Of a private one, only how many times it was used. Not how, when, or by whom.
    pub total: u32,
}
impl Tally {
    pub fn never(&self) -> bool { self.n.iter().all(|h| h[2] == 0) }
    /// Opened or run: the two ways a chat uses something on purpose.
    pub fn meant(&self, span: usize) -> u32 { self.n[OPENED][span] + self.n[RAN][span] }
    pub fn meant_last(&self) -> i64 { self.last[OPENED].max(self.last[RAN]) }
    /// When it was last in front of a chat, in any way.
    pub fn latest(&self) -> i64 { self.last.into_iter().max().unwrap_or(0) }
}

#[derive(Default)]
pub struct Piece {
    pub id: i64,
    pub kind: usize,
    pub title: String,
    pub answer: String,
    pub subject: u32,
    pub project: u32,
    pub path: String,
    /// The hash of the version somebody read and cleared. Only that one's words show.
    pub sha: String,
    pub written: i64,
    pub changed: i64,
    pub words: u32,
    pub pictures: u32,
    pub copies: u32,
    pub made_in: String,
    pub private: bool,
    pub gone: bool,
    /// Only an explicit press can ask for this one. No path or hash comes with the list.
    pub can_open: bool,
    /// How many of its finds are in each of `STATES`.
    pub finds: [u16; 4],
    /// None until something has used it, which is most of them.
    pub tally: Option<Box<Tally>>,
    /// An old copy, a log, or somebody else's file. It's counted and found, and kept off the shelves.
    pub aside: bool,
    /// Its runs aren't all on record yet, so it's in no order of what's used most, and never said to be unused.
    pub partial: bool,
    /// What's on record of its runs is the least it can be, and none means it isn't known.
    pub least: bool,
    /// Why it isn't on the shelves, in the file's words.
    pub why: String,
    /// Its month as one number, so months sort.
    pub month: i32,
}
impl Piece {
    pub fn used(&self) -> &Tally { static NONE: Tally = Tally { n: [[0; SPANS]; WAYS], chats: [0; SPANS], starts: [0; SPANS], last: [0; WAYS], unsure: 0, total: 0 }; self.tally.as_deref().unwrap_or(&NONE) }
    fn tally(&mut self) -> &mut Tally { self.tally.get_or_insert_default() }
    pub fn date(&self) -> i64 { self.changed.max(self.written) }
    /// Whether nothing inside it may show: it's private, or the file gives only its name. One with no path is never read,
    /// never searched inside, and never opened from here.
    pub fn shut(&self) -> bool { self.private || self.path.is_empty() }
    /// Whether it's to be hidden, wholly or all but its name. One that only changed since it was cleared isn't.
    pub fn hidden(&self) -> bool { self.private || self.why.starts_with(NAME_ONLY) }
    /// Why its words don't show right now, if they don't: it's private, only its name shows, its file is gone, or its file isn't
    /// the version somebody cleared. A folder is never one of those: it has no words anybody could have read.
    pub fn kept_back(&self, made: i64, now: i64) -> Option<String> {
        let p = Path::new(&self.path);
        if self.private { return Some("It's private, so only how often it's used shows here.".into()) }
        if self.gone { return Some(GONE.into()) }
        if self.can_open { return Some("Choose Read to see the checked text.".into()) }
        if self.why.starts_with(NAME_ONLY) { return Some(if unfinished(&self.why) { "Nobody has read all of it yet, so its text isn't shown here." } else { "This mentions private things, so its text isn't shown here." }.into()) }
        if local() && !self.path.is_empty() && !self.sha.is_empty() { return None }
        if !self.path.is_empty() && !p.exists() { return Some("The file isn't there any more.".into()) }
        if !self.path.is_empty() && p.is_dir() { return Some("It's a folder, so it doesn't open from here.".into()) }
        (self.path.is_empty() || !still_checked(p, &self.sha)).then(|| newer(made, now))
    }
}
#[link(name = "bcrypt", kind = "raw-dylib")]
unsafe extern "system" {
    fn BCryptHash(which: isize, secret: *const u8, secret_n: u32, input: *const u8, n: u32, out: *mut u8, out_n: u32) -> i32;
}
/// The SHA-256 of a file's bytes, in small letters. Windows works it out. Nothing for a folder, or one that can't be read.
pub fn sha(p: &Path) -> Option<String> {
    digest(&std::fs::read(p).ok()?)
}
pub(super) fn digest(b: &[u8]) -> Option<String> {
    let mut out = [0u8; 32];
    // SAFETY: both buffers are as long as they're said to be, and 0x41 is Windows' own handle for SHA-256.
    let r = unsafe { BCryptHash(0x41, std::ptr::null(), 0, b.as_ptr(), u32::try_from(b.len()).ok()?, out.as_mut_ptr(), 32) };
    (r == 0).then(|| out.iter().map(|b| format!("{b:02x}")).collect())
}
/// Whether a file is still the exact one somebody read and cleared. Asked after it's been read, so a change while it was being
/// read counts too.
pub fn as_checked(p: &Path, cleared: &str) -> bool { cleared.len() == 64 && sha(p).is_some_and(|s| s.eq_ignore_ascii_case(cleared)) }
/// The same, for asking about many at once: a file is read again only when its time or its size is another one.
pub fn still_checked(p: &Path, cleared: &str) -> bool { cleared.len() == 64 && known_sha(p).is_some_and(|s| s.eq_ignore_ascii_case(cleared)) }
/// The hashes of the pictures somebody has looked at. Reading a report's words says nothing of what's in its pictures.
static PICTURES: std::sync::RwLock<Option<std::collections::HashSet<String>>> = std::sync::RwLock::new(None);
static APPROVAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub(super) fn revision()->u64 { APPROVAL.load(std::sync::atomic::Ordering::Acquire) }
pub fn looked_at(all: std::collections::HashSet<String>) {
    let mut current=PICTURES.write().unwrap();
    if current.as_ref()!=Some(&all) {
        *current=Some(all);
        APPROVAL.fetch_add(1,std::sync::atomic::Ordering::Release);
    }
}
pub(super) fn approved(hash:&str)->bool {PICTURES.read().unwrap().as_ref().is_some_and(|s|s.contains(hash))}
fn listed(sha: impl FnOnce() -> Option<String>) -> bool { let all = PICTURES.read().unwrap(); all.as_ref().is_some_and(|all| !all.is_empty() && sha().is_some_and(|s| all.contains(&s))) }
/// Whether a picture is one of those, by its bytes. The first remembers a file by its time and size. The second reads it again.
static LOCAL_IMAGES: std::sync::RwLock<Option<std::collections::HashSet<PathBuf>>> = std::sync::RwLock::new(None);
pub fn local_images(paths:std::collections::HashSet<PathBuf>) { *LOCAL_IMAGES.write().unwrap()=Some(paths); }
pub fn local_image(p:&Path) -> bool { LOCAL_IMAGES.read().unwrap().as_ref().is_none_or(|images|images.contains(p)) }
pub fn picture_checked(p: &Path) -> bool {
    if local() && LOCAL_IMAGES.read().unwrap().is_some() {
        return local_image(p) && super::scan::image_hash(p).is_some_and(|h|approved(&h))
    }
    listed(|| known_sha(p))
}
pub fn picture_as_checked(p: &Path) -> bool { listed(|| sha(p)) }
fn known_sha(p: &Path) -> Option<String> {
    type Seen = HashMap<PathBuf, (std::time::SystemTime, u64, String)>;
    static SEEN: std::sync::LazyLock<std::sync::Mutex<Seen>> = std::sync::LazyLock::new(Default::default);
    let (t, n) = std::fs::metadata(p).ok().filter(|m| m.is_file()).and_then(|m| Some((m.modified().ok()?, m.len())))?;
    if let Some(s) = SEEN.lock().unwrap().get(p).filter(|s| s.0 == t && s.1 == n) { return Some(s.2.clone()) }
    let is = sha(p)?;
    SEEN.lock().unwrap().insert(p.into(), (t, n, is.clone()));
    Some(is)
}
/// Whether a piece may show at this moment. It asks the file on disk again, because one can be hidden after a page was drawn.
/// Anything that can't be asked or isn't certain is a no.
pub fn clear_now(p: &Piece) -> bool {
    if p.shut() || p.hidden() || p.gone || closed() { return false }
    if local() { return super::scan::checked(Path::new(&p.path), &p.sha).is_some() }
    let Ok(db) = Db::open(&file()) else { return false };
    let (mut ready, mut same, mut why) = (false, false, false);
    let asked = db.each("select private_ready, unread is not null from about", &[], |r| ready = r.n(0) != 0 && r.n(1) != 0).is_ok()
        && db.each("select private, gone, path, sha256 from pieces where id=?", &[Put::N(p.id)], |r| same = r.n(0) == 0 && r.n(1) == 0 && r.s(2).trim().replace('\\', "/") == p.path && r.s(3).trim() == p.sha).is_ok();
    // An early file has no such column, and then there's no such reason.
    let _ = db.each("select 1 from pieces where id=? and why_hidden like 'Name only%'", &[Put::N(p.id)], |_| why = true);
    // Only a file with the hash somebody cleared. A folder has none, so neither a link nor a button ever opens one.
    asked && ready && same && !why && as_checked(Path::new(&p.path), &p.sha)
}
/// What the page says of one that isn't. `made` is when the Library's file was written, which is the last check.
pub fn newer(made: i64, now: i64) -> String {
    let at = if made >= midnight(now, 0) { crate::load::clock(made) } else { super::shelf::moment(made) };
    format!("It's changed since it was last checked, at {at}. Its text shows after the next check.")
}
const SHUT: &str = "It can't be opened from here right now.";
pub const GONE: &str = "The file isn't there any more.";

/// The list can be old. Check the current decision before looking in the separate file.
pub fn open_named(id: i64, made: i64) -> Result<Vec<super::page::Block>, String> {
    let before = stamp().ok_or(SHUT)?;
    let db = Db::open(&file()).map_err(|_| SHUT)?;
    db.each("begin", &[], |_| {}).map_err(|_| SHUT)?;
    let (mut allowed, mut gone) = (false, false);
    db.each("select gone, private, can_open, why_hidden from pieces where id=? and
        (select private_ready=1 and made=? and made>0 and unread is not null from about)",
        &[Put::N(id), Put::N(made)], |r| {
            gone = r.s(0) == "1" && r.s(1) == "0";
            allowed = r.s(0) == "0" && r.s(1) == "0" && r.s(2) == "1" && r.s(3).trim() == OPENABLE
        }).map_err(|_| SHUT)?;
    if gone { return Err(GONE.into()) }
    if !allowed || closed() { return Err(SHUT.into()) }
    let withheld = private_copies(&db).map_err(|_| SHUT)?;
    let opens = Db::open(&file().with_file_name("opens.db")).map_err(|_| SHUT)?;
    let mut result = Err(SHUT.to_owned());
    opens.each("select path, sha256 from opens where id=? and (select made from about)=? limit 1",
        &[Put::N(id), Put::N(made)], |r| {
            // The path lives only for this row. Never pass it to a cache or print an OS error.
            if !withheld.contains(&r.s(1).to_ascii_lowercase()) {
                result = checked_text(Path::new(r.s(0)), r.s(1));
            }
        }).map_err(|_| SHUT)?;
    if stamp() != Some(before) { return Err(SHUT.into()) }
    result
}

fn checked_text(path: &Path, sha: &str) -> Result<Vec<super::page::Block>, String> {
    if !path.is_absolute() || path.to_string_lossy().starts_with(['/', '\\']) || sha.len() != 64 || closed() {
        return Err(SHUT.into())
    }
    let bytes = std::fs::read(path).map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { GONE } else { SHUT })?;
    if !digest(&bytes).is_some_and(|s| s.eq_ignore_ascii_case(sha)) {
        return Err("The file has changed since it was checked.".into())
    }
    super::page::checked(path, &bytes)
}

/// What reading a damaged file gives.
pub const BROKEN: &str = "broken";
/// How the file starts its reason for giving a piece's name and nothing from inside it.
const NAME_ONLY: &str = "Name only";
const OPENABLE: &str = "Name only: its text is private";
/// The one such reason that isn't about what's inside. Its name, its answer, and its finds were each read and cleared, so they
/// show. It has to say exactly this: any other reason hides all but the name.
fn unfinished(why: &str) -> bool { why.trim() == "Name only: nobody has read its full text yet" }

#[derive(PartialEq)]
pub struct Find { pub id: String, pub piece: i64, pub text: String, pub state: usize, pub why: String, pub place: String }
pub struct Step { pub name: String, pub ran: i64, pub count: i64, pub waiting: i64, pub fault: String }
pub struct Lost { pub words: String, pub times: u32, pub last: i64 }
pub struct Search { pub at: i64, pub words: String, pub chat: String, pub results: i64, pub opened: i64 }

#[derive(Default)]
pub struct Books {
    pub local: Option<super::scan::Local>,
    pub pieces: Vec<Piece>,
    pub at: HashMap<i64, u32>,
    pub subjects: Vec<String>,
    pub projects: Vec<String>,
    /// Whether the subjects can be trusted. Until then pieces are grouped by project.
    pub sorted: bool,
    /// Whether what's loaded when a helper starts is all on record.
    pub helpers: bool,
    /// Whether every use is on record. Until then a count is the least it can be, and nothing is said to be unused.
    pub counted: bool,
    /// The hashes of the pictures somebody has looked at.
    pub pictures: std::collections::HashSet<String>,
    /// Pieces nobody has read since they were new. The file says how many, and nothing else about them.
    pub unread: i64,
    /// Reports in all, on the shelves, private, set aside, and gone. A report is counted once.
    pub shelved: [i64; 5],
    pub finds: Vec<Find>,
    pub steps: Vec<Step>,
    /// Searches that found nothing, the ones asked most first, for each span.
    pub lost: [Vec<Lost>; SPANS],
    /// Since when searches are on record, how many, what they gave, and how much of that is a piece here.
    pub looked: [i64; 4],
    pub recent: Vec<Search>,
    pub names: HashMap<String, String>,
    /// Chats that had anything loaded when they started, for each span.
    pub starts: [u32; SPANS],
    /// Opens yesterday, by the same time of day.
    pub yesterday: u32,
    /// The piece opened last, when, and by which chat.
    pub last: Option<(i64, i64, String)>,
    pub from: i64,
    pub made: i64,
    /// Which chats opened each report, read right after the rest.
    pub loans: std::sync::Arc<super::loans::Log>,
}

/// One chat's use of one piece in one way.
pub struct Use { pub chat: String, pub name: String, pub how: usize, pub times: u32, pub last: i64, pub helper: bool, pub tool: String, pub sure: bool }
#[derive(Default)]
pub struct Uses { pub by: Vec<Use>, /// Uses on each day, oldest first, by how.
    pub days: Vec<(i64, [u32; WAYS])> }

/// A compatible catalogue must be selected explicitly. Never fall back to a different profile.
pub fn local() -> bool { std::env::var_os("PC_MAP_KNOWLEDGE").is_none() }
pub fn file() -> PathBuf {
    std::env::var_os("PC_MAP_KNOWLEDGE").map(PathBuf::from)
        .unwrap_or_else(|| crate::save::folder().join("knowledge.db"))
}
pub fn index() -> PathBuf { file().with_file_name("library.db") }

/// Whether the scan has closed the Library, by a file beside its own called `knowledge.closed`. A busy database can keep the
/// scan waiting before it can say so in there. What's in the file is never read, and if nobody can say whether it's there, it is.
pub fn closed() -> bool { !local() && there(std::fs::symlink_metadata(file().with_file_name("knowledge.closed"))) }
fn there<T>(r: std::io::Result<T>) -> bool { !matches!(r, Err(e) if e.kind() == std::io::ErrorKind::NotFound) }

/// None while it's closed. Changes whenever the file does. New rows can wait in the file beside it, so that one counts too.
/// Two changes made close together can leave the same date and size, so SQLite's own count of changes (4 bytes, 24 into the
/// file) is read as well.
pub type Stamp = ([(std::time::SystemTime, u64); 2], Option<[u8; 4]>);
pub fn stamp() -> Option<Stamp> {
    use std::os::windows::fs::FileExt;
    if local() { return Some(([(std::time::UNIX_EPOCH, super::scan::generation()); 2], None)) }
    if closed() { return None }
    let one = |p: PathBuf| std::fs::metadata(p).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
    let mut beside = file().into_os_string();
    beside.push("-wal");
    // An empty one says nothing: even opening the file to read makes a new one.
    let mut n = [0; 4];
    let changes = std::fs::File::open(file()).and_then(|f| f.seek_read(&mut n, 24)).is_ok_and(|got| got == 4).then_some(n);
    Some(([one(file())?, one(beside.into()).filter(|w| w.1 > 0).unwrap_or((std::time::UNIX_EPOCH, 0))], changes))
}

/// Midnight here, `back` days ago.
pub fn midnight(now: i64, back: i64) -> i64 {
    use chrono::{Duration, Local, TimeZone};
    let Some(d) = Local.timestamp_opt(now, 0).single().map(|t| t.date_naive() - Duration::days(back)) else { return now - 86_400 * (back + 1) };
    // A day that starts with a clock change begins an hour late.
    (0..3).find_map(|h| Local.from_local_datetime(&d.and_hms_opt(h, 0, 0)?).earliest()).map_or(now - 86_400 * (back + 1), |t| t.timestamp())
}

/// A plugin's files can be dated to the first second there is, which is no date at all.
fn dated(t: i64) -> i64 { if t < 86_400 * 366 { 0 } else { t } }

/// A month as one number, so months sort.
pub fn month(t: i64) -> i32 {
    use chrono::{Datelike, Local, TimeZone};
    if t <= 0 { return 0 }
    Local.timestamp_opt(t, 0).single().map_or(0, |d| d.year() * 12 + d.month0() as i32)
}

/// What was looked for, without what else was on the line it was typed on. Nothing when the record has only a script's
/// own name for the words, such as `$q`.
fn asked(s: &str) -> String {
    let s = [" 2>", " >", " |", " &&", " ;"].iter().fold(s.trim(), |s, cut| s.split(cut).next().unwrap_or("")).trim();
    let s = ['"', '\''].iter().find_map(|q| s.strip_prefix(*q)?.strip_suffix(*q)).unwrap_or(s).trim();
    if s.starts_with('-') || s.starts_with('$') && !s.contains(' ') { String::new() } else { s.into() }
}

fn how(s: &str) -> Option<usize> { HOWS.iter().position(|h| *h == s) }

/// Reads the whole file. One that's damaged says so wherever the damage is met: it can open well and fail halfway through.
pub fn read(now: i64) -> Result<Books, String> {
    let open = || if closed() { Err("unchecked".to_owned()) } else { Ok(()) };
    // Asked again once it's read, because it can be closed meanwhile.
    open()?;
    let was = stamp();
    let mut b = read_file(now)?;
    b.loans = std::sync::Arc::new(super::loans::after(was));
    open().map(|_| b)
}
fn read_file(now: i64) -> Result<Books, String> { read_all(now).map_err(|e| if damaged(&e) { BROKEN.into() } else { e }) }
fn damaged(e: &str) -> bool { e.contains("malformed") || e.contains("not a database") }

/// Asks for something an older file may not have, and says whether it's there. Only the file's own word that there's no such
/// thing counts as not there. Anything else that stops the question is a failed read, like any other.
fn asks(db: &Db, sql: &str, f: impl FnMut(&super::db::Row)) -> Result<bool, String> {
    match db.each(sql, &[], f) {
        Err(e) if e.starts_with("no such column") || e.starts_with("no such table") => Ok(false),
        got => got.map(|_| true),
    }
}

// The publisher normally redacts both copies. When a legacy row still carries a
// digest, apply its private decision even if only one of the two rows is marked.
fn private_copies(db: &Db) -> Result<std::collections::HashSet<String>, String> {
    let mut sums = std::collections::HashSet::new();
    asks(db, "select sha256 from pieces where private<>0 and length(sha256)=64", |r| {
        sums.insert(r.s(0).to_ascii_lowercase());
    })?;
    Ok(sums)
}

fn read_all(now: i64) -> Result<Books, String> {
    let p = file();
    if !p.is_file() { return Err("none".into()) }
    // An empty one opens as a good file with no tables. It was cut off as it was written.
    if p.metadata().is_ok_and(|m| m.len() == 0) { return Err(BROKEN.into()) }
    let db = Db::open(&p)?;
    // Everything below sees the file as it is now, even if it's written to halfway.
    db.each("begin", &[], |_| {})?;
    let saved = super::ONLY_LOOK.load(std::sync::atomic::Ordering::Relaxed) && std::env::var_os("PC_MAP_KNOWLEDGE").is_none();
    let withheld = private_copies(&db)?;
    let mut left_out = std::collections::HashSet::new();
    let mut b = Books::default();
    let spans = [midnight(now, 0), midnight(now, 6), 0];
    let (mut subjects, mut projects) = (HashMap::new(), HashMap::new());
    fn index(all: &mut Vec<String>, known: &mut HashMap<String, u32>, s: &str) -> u32 {
        if let Some(i) = known.get(s) { return *i }
        all.push(s.into());
        known.insert(s.into(), all.len() as u32 - 1);
        all.len() as u32 - 1
    }
    // A file from before this column has nothing set aside.
    let aside = asks(&db, "select aside from pieces limit 1", |_| {})?;
    let least = asks(&db, "select runs_at_least from pieces limit 1", |_| {})?;
    // The file says which parts of itself can be trusted yet. A part it doesn't mention can't be.
    let ready = |what: &str| { let mut yes = false; asks(&db, &format!("select {what} from about"), |r| yes = r.n(0) != 0).map(|_| yes) };
    let (runs, answers) = (ready("runs_complete")?, ready("answers_ready")?);
    let other = asks(&db, "select not_research from pieces limit 1", |_| {})?;
    let sums = asks(&db, "select sha256 from pieces limit 1", |_| {})?;
    let opens = asks(&db, "select can_open from pieces limit 1", |_| {})?;
    let why = asks(&db, "select why_hidden from pieces limit 1", |_| {})?;
    // Until its private pieces are checked, none of it shows, to a test either.
    if !ready("private_ready")? { return Err("unchecked".into()) }
    // A file that doesn't say how many nobody has read was made before that rule, and could have them in it.
    let mut unread = None;
    asks(&db, "select unread from about", |r| unread = r.s(0).parse::<i64>().ok())?;
    b.unread = unread.ok_or("unchecked")?;
    b.counted = ready("uses_ready")?;
    // The pictures somebody has looked at. With no such table there are none.
    asks(&db, "select sha256 from pictures", |r| { b.pictures.insert(r.s(0).trim().to_ascii_lowercase()); })?;
    looked_at(b.pictures.clone());
    b.sorted = ready("subjects_ready")?;
    b.helpers = ready("starts_complete")?;
    // The newest first, so every list is in order already. Keep an explicit gone notice even if there are no uses or finds.
    let explicit_gone = if why { "why_hidden='Gone: the file is no longer there'" } else { "0" };
    let sql = format!("select id, kind, title, answer, subject, project, path, written, changed, words, pictures, copies, made_in, private, gone, {}, {}, {}, {}, {}, {} from pieces where gone=0 or {explicit_gone} or id in (select piece from uses) or id in (select piece from finds) order by max(ifnull(written,0), ifnull(changed,0)) desc, id", if aside { "aside" } else { "0" }, if least { "ifnull(runs_at_least,0)" } else { "0" }, if why { "ifnull(why_hidden,'')" } else { "''" }, if other { "ifnull(not_research,0)" } else { "0" }, if sums { "ifnull(sha256,'')" } else { "''" }, if opens { "can_open" } else { "0" });
    db.each(&sql, &[], |r| {
        let Some(kind) = KINDS.iter().position(|k| k.0 == r.s(1)) else { return };
        // With only its name to show, a path or an answer that's still in the file isn't taken in either.
        let only = r.s(17).trim().starts_with(NAME_ONLY);
        let path = if only { String::new() } else { r.s(6).trim().replace('\\', "/") };
        // A picture saved by a test never has his private ones in it. Made-up ones are only marked.
        let private = r.n(13) != 0 || crate::load::private(&path)
            || (!withheld.is_empty() && withheld.contains(&r.s(19).to_ascii_lowercase()));
        if r.n(18) != 0 { left_out.insert(r.n(0)); return }
        if private || only && !unfinished(r.s(17)) { left_out.insert(r.n(0)); }
        if private && saved { return }
        b.at.insert(r.n(0), b.pieces.len() as u32);
        // Of a private one, nothing is kept but its kind, its subject, and how often it's used. What was never read in can't show.
        if private {
            b.pieces.push(Piece { id: r.n(0), kind, title: format!("A private {}", KINDS[kind].2), subject: index(&mut b.subjects, &mut subjects, if b.sorted { r.s(4).trim() } else { "" }), project: index(&mut b.projects, &mut projects, ""), private, ..Default::default() });
            return
        }
        b.pieces.push(Piece {
            id: r.n(0), kind, title: r.s(2).trim().into(), answer: if r.n(15) != 0 || !answers || only && !unfinished(r.s(17)) { String::new() } else { r.s(3).trim().into() },
            subject: index(&mut b.subjects, &mut subjects, if b.sorted { r.s(4).trim() } else { "" }), project: index(&mut b.projects, &mut projects, r.s(5).trim()),
            private, path, sha: if only { String::new() } else { r.s(19).trim().into() },
            can_open: r.s(17).trim() == OPENABLE && r.n(14) == 0 && r.n(20) == 1,
            written: dated(r.n(7)), changed: dated(r.n(8)), words: r.n(9) as u32, pictures: r.n(10) as u32, copies: r.n(11).max(1) as u32, made_in: r.s(12).into(), gone: r.n(14) != 0, aside: r.n(15) != 0 || r.n(14) != 0, why: r.s(17).trim().into(), partial: !runs && KINDS[kind].0 == "tool", least: r.n(16) != 0 || !runs && matches!(KINDS[kind].0, "tool" | "skill"), month: month(dated(r.n(7).max(r.n(8)))), ..Default::default()
        });
    })?;
    // Counted from what's here, so the parts always add up to what the pages show.
    for q in b.pieces.iter().filter(|q| q.kind == 0) { b.shelved[0] += 1; b.shelved[if q.private { 2 } else if q.gone { 4 } else if q.aside { 3 } else { 1 }] += 1 }
    let two = [Put::N(spans[0]), Put::N(spans[1])];
    db.each("select piece, how, sum(at>=?1), sum(at>=?2), count(*), max(at) from uses where sure=1 group by piece, how", &two, |r| {
        let (Some(i), Some(h)) = (b.at.get(&r.n(0)), how(r.s(1))) else { return };
        let u = b.pieces[*i as usize].tally();
        u.n[h] = [r.n(2) as u32, r.n(3) as u32, r.n(4) as u32];
        u.last[h] = r.n(5);
    })?;
    db.each("select piece, how='loaded at start', count(distinct case when at>=?1 then chat end), count(distinct case when at>=?2 then chat end), count(distinct chat) from uses where sure=1 and how in ('opened','run','loaded at start') group by 1, 2", &two, |r| {
        let Some(i) = b.at.get(&r.n(0)) else { return };
        let u = b.pieces[*i as usize].tally();
        *(if r.n(1) == 0 { &mut u.chats } else { &mut u.starts }) = [r.n(2) as u32, r.n(3) as u32, r.n(4) as u32];
    })?;
    db.each("select piece, count(*) from uses where sure is not 1 or how is null or how not in ('opened','search result','shown by a hook','loaded at start','run') group by piece", &[], |r| if let Some(i) = b.at.get(&r.n(0)) { b.pieces[*i as usize].tally().unsure = r.n(1) as u32 })?;
    db.each("select count(distinct case when at>=?1 then chat end), count(distinct case when at>=?2 then chat end), count(distinct chat) from uses where sure=1 and how='loaded at start'", &two, |r| b.starts = [r.n(0) as u32, r.n(1) as u32, r.n(2) as u32])?;
    let yesterday = midnight(now, 1);
    db.each("select piece, count(*) from uses where sure=1 and how='opened' and at>=?1 and at<=?2 group by piece", &[Put::N(yesterday), Put::N(yesterday + now - spans[0])], |r| if b.at.contains_key(&r.n(0)) { b.yesterday += r.n(1) as u32 })?;
    db.each("select piece, at, chat from uses where sure=1 and how='opened' order by at desc limit 500", &[], |r| if b.last.is_none() && b.at.get(&r.n(0)).is_some_and(|i| !b.pieces[*i as usize].private) { b.last = Some((r.n(0), r.n(1), r.s(2).into())) })?;
    // Of a private one there's how many times, and nothing else. The file leaves the rest of its rows blank, with no date.
    for q in b.pieces.iter_mut().filter(|q| q.private) { q.tally = None }
    db.each("select piece, count(*) from uses where sure=1 group by piece", &[], |r| if let Some(i) = b.at.get(&r.n(0)) { let q = &mut b.pieces[*i as usize]; if q.private { q.tally().total = r.n(1) as u32 } })?;
    // One row that says it's private is enough, whatever name another row still has.
    db.each("select chat, case when max(chat_title='A private chat') then 'A private chat' else ifnull(max(case when chat_title like 'A chat, title not read yet%' then chat_title end), max(chat_title)) end from uses where chat<>'' group by chat", &[], |r| { b.names.insert(r.s(0).into(), r.s(1).trim().into()); })?;
    db.each("select piece, text, state, why, \"where\", id from finds", &[], |r| {
        let Some(state) = STATES.iter().position(|s| s.0 == r.s(2)) else { return };
        // A find can have no report. One that names a report the file doesn't have stays out: it may have been taken out to hide it.
        if left_out.contains(&r.n(0)) || r.n(0) != 0 && !b.at.contains_key(&r.n(0)) { return }
        if let Some(i) = b.at.get(&r.n(0)) { b.pieces[*i as usize].finds[state] += 1 }
        b.finds.push(Find { id: r.s(5).into(), piece: r.n(0), text: r.s(1).trim().into(), state, why: r.s(3).trim().into(), place: r.s(4).trim().into() });
    })?;
    db.each("select name, last_ran, count_today, waiting, fault from steps order by rowid", &[], |r| b.steps.push(Step { name: r.s(0).into(), ran: r.n(1), count: r.n(2), waiting: r.n(3), fault: r.s(4).trim().into() }))?;
    for (k, s) in spans.iter().enumerate() {
        let mut same: HashMap<String, usize> = HashMap::new();
        db.each("select words, at from searches where results=0 and at>=? order by at desc", &[Put::N(*s)], |r| {
            let w = asked(r.s(0));
            let i = *same.entry(w.to_lowercase()).or_insert(b.lost[k].len());
            if i == b.lost[k].len() { b.lost[k].push(Lost { words: w, times: 0, last: r.n(1) }) }
            b.lost[k][i].times += 1;
        })?;
        b.lost[k].sort_by_key(|l| (std::cmp::Reverse((l.times, l.last)), l.words.clone()));
    }
    db.each("select min(at), count(*), sum(results) from searches", &[], |r| b.looked = [r.n(0), r.n(1), r.n(2), 0])?;
    db.each("select count(*) from uses where sure=1 and how='search result'", &[], |r| b.looked[3] = r.n(0))?;
    db.each("select at, words, chat, results, ifnull(opened,0) from searches order by at desc limit 60", &[], |r| b.recent.push(Search { at: r.n(0), words: asked(r.s(1)), chat: r.s(2).into(), results: r.n(3), opened: if b.at.get(&r.n(4)).is_some_and(|i| b.pieces[*i as usize].private) { -1 } else { r.n(4) } }))?;
    // An early file may have no word on where its records start: then it's the first use in it.
    if !asks(&db, "select uses_from, made from about", |r| (b.from, b.made) = (r.n(0), r.n(1)))? || b.from == 0 {
        db.each("select min(at) from uses where at>0", &[], |r| b.from = r.n(0))?;
    }
    if b.made == 0 { b.made = stamp().and_then(|s| s.0[0].0.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64) }
    Ok(b)
}

/// What the file calls a chat it won't name.
pub const HIDDEN: &str = "A private chat";
/// A chat's name, if `names` gives it one. The Library's own `names` are the file's, without the ones the map hides. A name
/// left out of the file never comes from the map: it was left out on purpose. Without a name here there's no way to the chat either, by opening it or by its card.
pub fn named<'a>(names: &'a HashMap<String, String>, chat: &str) -> Option<&'a str> { names.get(chat).map(String::as_str).filter(|n| !n.is_empty() && *n != HIDDEN && !n.starts_with(UNREAD)) }
/// How the file starts what it calls a chat whose title nobody has read. The day follows. It's shown, and leads nowhere.
pub const UNREAD: &str = "A chat, title not read yet";
/// A search nobody has read the words of. It says so and its day, and there's nothing in it to look for.
pub fn unasked(words: &str) -> bool { words.is_empty() || words.starts_with("A search, not read yet") }
/// What a chat is called on the page, whether or not there's a way to it.
pub fn called<'a>(names: &'a HashMap<String, String>, chat: &str) -> Option<&'a str> { names.get(chat).map(String::as_str).filter(|n| !n.is_empty()) }
/// Which chat wrote something, in words.
pub fn written_by(names: &HashMap<String, String>, chat: &str) -> String {
    match named(names, chat) {
        Some(n) => n.into(),
        None if chat.is_empty() => "Not known. No record says which chat wrote it.".into(),
        None if names.contains_key(chat) => called(names, chat).unwrap_or(HIDDEN).into(),
        None => "The records don't name the chat that wrote it.".into(),
    }
}

/// Who used one piece, and when.
pub fn uses(piece: i64, now: i64) -> Result<Uses, String> {
    if local() { return Ok(Uses::default()) }
    let db = Db::open(&file())?;
    let mut u = Uses::default();
    db.each("select chat, max(chat_title), how, count(*), max(at), max(helper), max(tool), sure from uses where piece=? group by chat, how, sure order by 5 desc", &[Put::N(piece)], |r| if let Some(h) = how(r.s(2)) { u.by.push(Use { chat: r.s(0).into(), name: r.s(1).into(), how: h, times: r.n(3) as u32, last: r.n(4), helper: r.n(5) != 0, tool: r.s(6).into(), sure: r.n(7) != 0 }) })?;
    let starts: Vec<i64> = (0..14).rev().map(|d| midnight(now, d)).collect();
    u.days = starts.iter().map(|s| (*s, [0; WAYS])).collect();
    db.each("select at, how from uses where piece=? and sure=1 and at>=?", &[Put::N(piece), Put::N(starts[0])], |r| if let (Some(h), Some(d)) = (how(r.s(1)), starts.iter().rposition(|s| *s <= r.n(0))) { u.days[d].1[h] += 1 })?;
    Ok(u)
}

/// What one chat had in front of it: the piece, how, how often, and when last.
pub fn read_by(chat: &str) -> Result<Vec<(i64, [u32; WAYS], i64)>, String> {
    let db = Db::open(&file())?;
    let mut v: Vec<(i64, [u32; WAYS], i64)> = vec![];
    db.each("select piece, how, count(*), max(at) from uses where chat=? and sure=1 group by piece, how order by piece", &[Put::S(chat)], |r| {
        let Some(h) = how(r.s(1)) else { return };
        if v.last().is_none_or(|l| l.0 != r.n(0)) { v.push((r.n(0), [0; WAYS], 0)) }
        let l = v.last_mut().unwrap();
        l.1[h] = r.n(2) as u32;
        l.2 = l.2.max(r.n(3));
    })?;
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chat that's hidden can have written a report that shows. With no row that names it, nothing here says its name,
    /// and nothing leads to it, though the map has it by the same id.
    #[test]
    fn a_hidden_chat_stays_hidden() {
        let mut names: HashMap<String, String> = [("chat:open", "Build the shelves"), ("chat:private", HIDDEN), ("chat:blank", "")].map(|(a, b)| (a.into(), b.into())).into();
        assert_eq!(written_by(&names, "chat:open"), "Build the shelves");
        // No uses row at all, a row that says it's private, and a row with no name.
        for id in ["chat:gone from the file", "chat:private", "chat:blank"] {
            assert_eq!(named(&names, id), None, "{id}");
            assert!(!written_by(&names, id).contains("Build"));
        }
        assert_eq!(written_by(&names, "chat:private"), HIDDEN);
        assert_eq!(written_by(&names, "chat:gone from the file"), "The records don't name the chat that wrote it.");
        names.remove("chat:open");
        assert_eq!(named(&names, "chat:open"), None);
    }

    /// Two reasons for giving only a name, and the page says the true one.
    #[test]
    fn a_name_only_piece_says_why() {
        let say = |why: &str| Piece { why: why.into(), ..Default::default() }.kept_back(0, 0).unwrap();
        assert_eq!(say("Name only: nobody has read its full text yet"), "Nobody has read all of it yet, so its text isn't shown here.");
        assert_eq!(say("Name only: its text mentions private things"), "This mentions private things, so its text isn't shown here.");
    }

    /// A search whose words nobody has read has nothing in it to look for.
    #[test]
    fn a_search_not_read_yet_leads_nowhere() {
        assert!(unasked("") && unasked("A search, not read yet, 28 Dec") && !unasked("rocker rivals"));
    }

    #[test]
    fn a_search_is_only_its_words() {
        for (line, words) in [("postgres portable 2>/dev/null", "postgres portable"), ("\"forum moderation\"", "forum moderation"), ("$q 2>", ""), ("$q", ""), ("--limit 4 $q", ""), ("rocker rivals", "rocker rivals")] { assert_eq!(asked(line), words, "{line}") }
    }
}

#[cfg(test)]
mod closed {
    #[test]
    fn the_library_is_closed_unless_the_file_is_surely_not_there() {
        use std::io::{Error, ErrorKind::*};
        assert!(!super::there::<()>(Err(Error::from(NotFound))));
        for e in [PermissionDenied, TimedOut, Other] { assert!(super::there::<()>(Err(Error::from(e))), "{e:?}") }
        assert!(super::there(Ok(())));
        assert!(super::there(std::fs::symlink_metadata("no|such")), "a place that can't be asked");
    }
}
