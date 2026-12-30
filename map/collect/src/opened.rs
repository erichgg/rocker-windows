//! Which chats only opened a file in Life. T3 keeps some 60,000 tool records, and going through all of them takes up to half a
//! minute. So the map does that beside its reads, in small steps, and keeps how far it got. A normal read looks only at new ones.
//! The first time it runs, a chat that opened one earlier can keep its name until the look back gets there.
use super::*;
use std::collections::BTreeSet;
use std::ffi::CString;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

const FILE: &str = "private-opened.json";
/// How many of T3's records one step goes through. Each step is a short read of its own, so T3 never waits for it.
const STEP: i64 = 2000;
/// Tests go in small steps and save the place after each one, unless they measure.
fn small() -> bool { cfg!(test) && std::env::var_os("PC_MAP_REAL_STEPS").is_none() }
const RECORDS: &str = "orchestration_v2_projection_turn_items";

/// How far the look back got. It's a place in T3's records and nothing about any chat.
#[derive(Serialize, serde::Deserialize, Default, Clone, PartialEq, Debug)]
pub(super) struct Upto {
    /// The rules it was done with. A newer map that knows more goes through all of them again.
    version: u32,
    /// A cursor for one protected folder cannot vouch for another.
    #[serde(default)]
    rules: String,
    /// The database it was, the last record it reached, and what that record was. If any of them isn't so now, the place means
    /// nothing, and it starts over.
    records: u64,
    pub row: i64,
    mark: u64,
    /// The records before it that hadn't ended or couldn't be placed. That can change while no map is open, so they're looked at
    /// again.
    #[serde(default)]
    pub unfinished: BTreeSet<i64>,
    /// A number for each chat it found. If the list doesn't have one of them any more, it starts over.
    #[serde(default)]
    found: BTreeSet<u64>,
}
impl Upto {
    fn save(&self, home: &Path) -> io::Result<()> {
        let at = remembered::folder(home);
        fs::create_dir_all(&at)?;
        // Not under the folder's lock, so the map's own saves never wait for it. Two maps can both write it, and either is right.
        let part = at.join(format!("{FILE}.{}.part", std::process::id()));
        let done = fs::write(&part, serde_json::to_vec(self)?).and_then(|_| fs::rename(&part, at.join(FILE)));
        if done.is_err() { let _ = fs::remove_file(&part); }
        done
    }
}
fn number(what: &impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    what.hash(&mut hash);
    hash.finish()
}

/// The files that chats opened with T3's own tool for it, whatever the provider: `Read`, or `view_image` for a picture. A folder
/// listing, a search, and a command are records of other kinds. One that hasn't ended is looked at again later, and one that
/// failed opened nothing. Whatever text it was given counts, under any name: a page or a line number leads nowhere.
fn opened(from: &str) -> String {
    format!(
        "SELECT DISTINCT 'wrote',id,e.thread_id,paths,
  {},at{} FROM (
  SELECT i.rowid AS at,CASE WHEN i.status IN ('pending','running','waiting') THEN i.rowid END AS id,i.thread_id,
   CASE WHEN i.status='completed' THEN (SELECT group_concat(g.value,char(10)) FROM json_tree(i.payload_json,'$.input') g
    WHERE g.type='text' AND (instr(lower(g.value),'life')>0 OR g.value LIKE 'file:%')) END AS paths
  FROM {from} AND i.type='dynamic_tool' AND json_extract(i.payload_json,'$.toolName') IN ('Read','view_image')) e
 WHERE paths IS NOT NULL OR id IS NOT NULL",
        t3::worked_in("e.thread_id"),
        ",NULL".repeat(10)
    )
}
/// For a normal read: the new records, and those that can't be placed yet. Those hadn't ended, or nobody can tell where their path
/// starts, as when their chat isn't there yet. So such a chat is hidden from the first map on.
/// The first read takes the ones still going, by T3's own index, and the few since the look back was last there, a minute ago if a
/// map was open. That's also the read after new settings or a crash. The look back does the rest.
pub(super) fn new(home: &Path, records: u64, last: i64, unfinished: &BTreeSet<i64>) -> String {
    let kept: Option<Upto> = fs::read(remembered::folder(home).join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let kept = kept.filter(|u| u.records == records);
    if let Some(u) = &kept && t3::policy(home).ok().is_none_or(|(_, policy)| u.rules != policy.folder_stamp()) {
        return format!("\nUNION ALL SELECT * FROM ({})", opened(&format!("{RECORDS} i WHERE 1")));
    }
    let kept = kept.unwrap_or_default();
    let unfinished = &(unfinished | &kept.unfinished);
    let mut all = vec![opened(&if last == 0 {
        format!(
            "(WITH RECURSIVE x(id) AS (SELECT min(thread_id) FROM {RECORDS} UNION ALL
 SELECT (SELECT min(thread_id) FROM {RECORDS} WHERE thread_id>x.id) FROM x WHERE x.id IS NOT NULL) SELECT id FROM x) x
 CROSS JOIN {RECORDS} i ON i.thread_id=x.id AND i.type='dynamic_tool' AND i.status IN ('pending','running','waiting') WHERE 1"
        )
    } else {
        format!("{RECORDS} i WHERE i.rowid>{}", last - 500)
    })];
    if last == 0 && kept.row > 0 {
        all.push(opened(&format!("{RECORDS} i WHERE i.rowid>max({},(SELECT max(rowid) FROM {RECORDS})-500)", kept.row)))
    }
    if !unfinished.is_empty() { all.push(these(unfinished)) }
    all.iter().map(|sql| format!("\nUNION ALL SELECT * FROM ({sql})")).collect()
}

fn these(rows: &BTreeSet<i64>) -> String {
    let ids = rows.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    opened(&format!("json_each('[{ids}]') o CROSS JOIN {RECORDS} i ON i.rowid=o.value WHERE 1"))
}

/// The last record up to `row`, and a number for what it was. T3 gives a freed number to a new record.
fn reached(path: &Path, row: i64) -> Read<(i64, u64)> {
    let sql = CString::new(format!("SELECT rowid,thread_id,type,json_extract(payload_json,'$.id') FROM {RECORDS} WHERE rowid<={row} ORDER BY rowid DESC LIMIT 1")).map_err(|_| INVALID)?;
    let rows = rocker::rows(path, &sql)?;
    let Some(r) = rows.first() else { return Ok((0, 0)) };
    Ok((live::value(r, 0)?.parse().map_err(|_| INVALID)?, number(r)))
}

/// Goes through what T3 has from where it last got to, and puts the chats that opened a file in Life on the list. The map reads
/// the list again when it changes. True if there was a new one, and `tell` is called for it at once: the rest can take a while,
/// or not finish. `stop` is asked before every step.
pub(super) fn look_back(home: &Path, stop: impl Fn() -> bool, tell: impl Fn()) -> Read<bool> {
    let path = home.join(".t3/userdata/statev2.sqlite");
    let records = system::identity(&path)?;
    let policy = t3::policy(home)?.1;
    let (machine, life) = (t3::machine(home)?, t3::Life::of(home, &policy));
    let old: Option<Upto> = fs::read(remembered::folder(home).join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let listed: BTreeSet<u64> = remembered::Remembered::load(home)?.ids.iter().map(number).collect();
    let mut upto = match old {
        Some(u) if u.version == 1 && u.rules == policy.folder_stamp() && u.records == records && u.row > 0 && u.found.is_subset(&listed) && reached(&path, u.row)? == (u.row, u.mark) => u,
        _ => Upto { version: 1, rules: policy.folder_stamp(), records, ..Default::default() },
    };
    let (mut news, mut saved, mut stored) = (false, Instant::now(), upto.clone());
    let last = reached(&path, i64::MAX)?.0;
    // First those that hadn't ended the last time, then on from the place, with the same overlap as a normal read has.
    let mut again = std::mem::take(&mut upto.unfinished);
    let mut row = (upto.row - 500).max(0);
    while !again.is_empty() || row < last {
        if stop() { break }
        let (sql, to) = if again.is_empty() {
            let to = (row + if small() { 50 } else { STEP }).min(last);
            (opened(&format!("{RECORDS} i WHERE i.rowid>{row} AND i.rowid<={to}")), to)
        } else {
            (these(&std::mem::take(&mut again)), row)
        };
        let (mut found, mut guess) = (BTreeSet::new(), false);
        for r in rocker::rows(&path, &CString::new(policy.named(&sql)).map_err(|_| INVALID)?)? {
            let (to, at) = (t3::leads(&r, &life), live::value(&r, 5)?.parse().map_err(|_| INVALID)?);
            if r[1].is_some() || to == t3::Led::Perhaps { upto.unfinished.insert(at); }
            guess |= to == t3::Led::Perhaps && !stored.unfinished.contains(&at);
            if to == t3::Led::Life { found.insert(format!("chat:{machine}:{}", live::value(&r, 2)?)); }
        }
        // Another file could have been put in its place while this one was read.
        if system::identity(&path)? != records { return Err("database replaced during the read".into()) }
        // The chats first, and only then how far it got. If the map closes in between, this part is gone through again.
        let any = !found.is_empty();
        if any {
            upto.found.extend(found.iter().map(number));
            let mut list = remembered::Remembered::load(home)?;
            if !found.is_subset(&list.ids) || !list.saved {
                let new = !found.is_subset(&list.ids);
                list.ids.append(&mut found);
                list.save(home);
                if new { tell() }
                news |= new;
                if !list.saved { return Err("The list of private chats couldn't be saved".into()) }
            }
        }
        row = to;
        if any || guess || row == last || small() || saved.elapsed() > Duration::from_secs(1) {
            if row > upto.row { (upto.row, upto.mark) = reached(&path, row)? }
            if upto != stored {
                upto.save(home).map_err(error)?;
                stored = upto.clone();
            }
            saved = Instant::now();
            // The map finds this one by the place, so only now.
            if guess { tell() }
        }
    }
    Ok(news)
}

/// Runs beside the map's reads until `stop` is set and the thread is woken. It starts when the first map is there, and looks
/// again every minute, so the place is always near the end, and records that were replaced are gone through too.
pub(super) fn beside(home: &Path, begin: &AtomicBool, stop: &AtomicBool, ask: &feed::Ask) {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
    // SAFETY: it's this thread's own handle. If it fails, the thread stays as it was.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    let stopped = || stop.load(Ordering::SeqCst);
    while !begin.load(Ordering::SeqCst) && !stopped() { std::thread::park_timeout(Duration::from_secs(1)) }
    while !stopped() {
        if !home.join(".t3/userdata/statev2.sqlite").try_exists().unwrap_or(true) {
            std::thread::park_timeout(Duration::from_secs(10));
            continue;
        }
        let look = std::panic::AssertUnwindSafe(|| look_back(home, stopped, || ask.now()));
        let done = std::panic::catch_unwind(look).unwrap_or_else(|_| Err("crashed".into()));
        let wait = match done {
            Ok(_) => 60,
            Err(_) => {
                remembered::say(home, "Looking through T3's older records for opened private files didn't finish. It's tried again.");
                if cfg!(test) { 1 } else { 10 }
            }
        };
        let until = Instant::now() + Duration::from_secs(wait);
        while !stopped() && Instant::now() < until { std::thread::park_timeout(until - Instant::now()) }
    }
}
