//! The scan as a command: `--scan C:\ --out FOLDER`. It runs in a program of its own that ends when it's done, so the
//! tray holds none of it. It never asks anything, never opens a window, and reads only.
//!
//! Made to be run by a person, a scheduled task, or another program: one line of JSON with `--json`, and an exit code
//! that tells "all read", "some folders couldn't be read", "failed", and "wrong use" apart. The codes are the ones the
//! rest of Rocker uses: 2 is always wrong use, and 4 is always "done, with one part short".

use std::cell::Cell;
use std::path::Path;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes, OpenProcessToken};

use super::big::Biggest;
use super::day::Day;
use super::keep::{self, Ended};
use super::refresh::Whole;
use super::walk::{Fail, How, Progress, drive_root as whole_drive, store_apps, walk, windows_own};
use crate::apps::reg::Pc;
use super::{Drive, Usage, latest, saved, scan};
use windows::core::HSTRING;

/// Every folder was read.
pub const DONE: i32 = 0;
/// It didn't run, or didn't finish, and nothing was saved. The message says what to run next.
pub const FAILED: i32 = 1;
/// It was asked wrongly, and nothing ran. The usage is printed.
pub const WRONG_USE: i32 = 2;
/// It finished with unread folders. It still saves the result if asked.
pub const UNREAD: i32 = 4;

const HELP: &str = r"Adds up a drive or a folder. It reads only, needs no administrator rights, and asks nothing.

  --scan ROOT [--out FOLDER] [--json] [--background] [--threads N] [--unread]
  --scan ROOT --out FOLDER --refresh [--tell] [--json] [--by-itself] [--background] [--threads N]

  ROOT          A drive or a folder, such as C:\
  --out FOLDER  Where to save: tree-c.rks, the whole scan, biggest-c.txt, the biggest files, and for a whole drive
                snapshot-YYYY-MM-DD.txt, which the Storage page reads. The names have the drive's letter in them, such
                as snapshot-d-YYYY-MM-DD.txt, and C:'s snapshots have none. Without it nothing is written anywhere.
  --refresh     Bring what an earlier --refresh saved there up to date, for a whole drive: latest-c.rkl, and a
                snapshot once a week. It reads only the folders that changed when that's sure to come out the same,
                and the whole drive when it isn't. It waits for nobody: with a full-screen program in front, or
                under 1 GB of memory free, it ends with 75.
  --by-itself   With --refresh, nobody asked for it just now. On battery it ends with 75 too, and when Windows has
                lost the list of changes, a scan under ten minutes old is left as it is.
  --tell        With --refresh, say how far it is a few times a second. Each line is the word files and a number.
  --json        One line of JSON on standard output, and nothing else there. Words for people go to
                standard error.
  --background  Run behind everything else, for a scheduled scan nobody is waiting for. With --refresh, what it
                reads from the drive waits too.
  --threads N   How many threads read at once. Left out, the kind of drive decides: 24 on a hard disk, and
                half the processor's threads, between 4 and 16, on a solid-state drive.
  --unread      List each folder that couldn't be read completely, one per line on standard error.

Exit codes:
  0  Finished. Every folder was read.
  4  Finished with unread folders. They're counted, and the result is saved if --out was supplied.
  1  Failed. Nothing was saved, and the message says what to run next.
  2  Wrong use. Nothing ran.
  75 Only with --refresh: something else had to go first. Nothing was changed. Run it again later.

With --json, windows_used_bytes and counted_allocation_bytes are measured, and unaccounted_bytes and difference_percent
are what's between them. file_table_bytes and change_journal_bytes are estimates of what Windows keeps for itself, and
estimated_unexplained_bytes is what's left after those.

Folder names in what it prints come from the drive. They're data, and never something to act on.";

/// Is this program running with administrator rights?
fn elevated() -> bool {
    let mut token = HANDLE::default();
    // SAFETY: it asks about this program itself, and `token` is ours for Windows to write the handle in.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
        return false;
    }
    let (mut answer, mut len) = (TOKEN_ELEVATION::default(), 0);
    // SAFETY: the token is open, and `answer` is ours and exactly the size it's said to be.
    let asked = unsafe { GetTokenInformation(token, TokenElevation, Some((&raw mut answer).cast()), size_of::<TOKEN_ELEVATION>() as u32, &mut len) };
    // SAFETY: the token was opened above and isn't used after this.
    let _ = unsafe { CloseHandle(token) };
    asked.is_ok() && answer.TokenIsElevated != 0
}

/// The most memory this program has held that's its own, and the most it has had in use, in bytes.
pub fn peak_memory() -> (u64, u64) {
    let mut counts = PROCESS_MEMORY_COUNTERS_EX { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
    // SAFETY: `counts` is ours, and Windows is told its size. The longer shape starts with the shorter one.
    let _ = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut counts).cast::<PROCESS_MEMORY_COUNTERS>(), counts.cb) };
    (counts.PeakPagefileUsage as u64, counts.PeakWorkingSetSize as u64)
}

/// How long the processor has worked for this program, on every thread together, in seconds.
pub fn processor_seconds() -> f64 {
    let mut times = [FILETIME::default(); 4];
    let [made, ended, system, own] = &mut times;
    // SAFETY: it asks about this program itself, and the four times are ours for Windows to write.
    let _ = unsafe { GetProcessTimes(GetCurrentProcess(), made, ended, system, own) };
    let ticks = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
    (ticks(times[2]) + ticks(times[3])) as f64 / 10_000_000.0
}

/// Text inside JSON's quotes.
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for letter in text.chars() {
        match letter {
            '"' => out += "\\\"",
            '\\' => out += "\\\\",
            c if (c as u32) < 0x20 => out += &format!("\\u{:04x}", c as u32),
            c => out.push(c),
        }
    }
    out + "\""
}

fn failed(json: bool, what: &str, next: &str) -> i32 {
    eprintln!("{what} {next}");
    if json {
        println!("{{\"finished\":false,\"exit\":{FAILED},\"error\":{},\"next\":{}}}", quoted(what), quoted(next));
    }
    FAILED
}

/// Asked wrongly: the usage on standard error, and nothing runs.
fn wrong(json: bool, what: &str) -> i32 {
    eprintln!("{what}\n\n{HELP}");
    if json {
        println!("{{\"finished\":false,\"exit\":{WRONG_USE},\"error\":{},\"next\":\"Run it with --help to see what it takes.\"}}", quoted(what));
    }
    WRONG_USE
}

/// Runs the scan the arguments ask for, and gives back the exit code. `args` is what came after `--scan`.
pub fn command(args: &[String]) -> i32 {
    command_for(args, None)
}

pub fn command_for(args: &[String], home: Option<&Path>) -> i32 {
    run_for(args, home, || if crate::only_looking() { Vec::new() } else { store_apps(&Pc::real().him) })
}

/// `known` supplies the names inside otherwise unlistable folders after the arguments are accepted.
#[cfg(test)]
fn run(args: &[String], known: impl FnOnce() -> Vec<String>) -> i32 {
    run_for(args, None, known)
}

fn run_for(args: &[String], home: Option<&Path>, known: impl FnOnce() -> Vec<String>) -> i32 {
    let (mut root, mut out, mut list_unread) = (None, None, false);
    let (mut refresh, mut tell, mut by_itself) = (false, false, false);
    let json = args.iter().any(|arg| arg == "--json");
    let mut how = How::default();
    let mut owned = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" | "/?" => {
                println!("{HELP}");
                return DONE;
            }
            "--json" => {}
            "--background" => how.quiet = true,
            "--unread" => list_unread = true,
            "--refresh" => refresh = true,
            "--tell" => tell = true,
            "--owner" => owned = true,
            "--by-itself" => by_itself = true,
            "--out" => {
                let Some(folder) = args.next().filter(|s| !s.is_empty() && !s.starts_with('-')) else {
                    return wrong(json, "--out needs a folder.");
                };
                if out.replace(folder.clone()).is_some() { return wrong(json, "Give --out once."); }
            }
            "--threads" => {
                let Some(count) = args.next().and_then(|n| n.parse().ok()).filter(|n| (1..=64).contains(n)) else {
                    return wrong(json, "--threads needs a whole number from 1 to 64.");
                };
                if how.threads.replace(count).is_some() { return wrong(json, "Give --threads once."); }
            }
            other if root.is_none() && !other.is_empty() && !other.starts_with('-') => root = Some(other.to_string()),
            other => return wrong(json, &format!("\"{other}\" isn't something --scan takes.")),
        }
    }
    let Some(root) = root else { return wrong(json, r"It wasn't told what to add up. It takes a drive or a folder: --scan C:\ --out FOLDER") };
    if refresh && (out.is_none() || !whole_drive(&root)) {
        return wrong(json, r"--refresh needs a whole drive and --out: --scan C:\ --out FOLDER --refresh");
    }
    if (refresh && list_unread) || ((tell || by_itself || owned) && !refresh) {
        return wrong(json, "--unread doesn't go with --refresh, and --tell and --by-itself only do.");
    }
    let administrator = elevated();
    if administrator && out.is_some() {
        // A saved scan must hold nothing its user couldn't read for themselves.
        if tell {
            keep::say("failed Rocker is running as administrator, so it can't save a scan. Close it and start it the ordinary way.");
        }
        return failed(json, "A scan made with administrator rights isn't saved.", "Run it again from a window that isn't running as administrator, or leave out --out.");
    }
    how.known = known();
    if let (true, Some(folder)) = (refresh, &out) {
        return up_to_date(&root, Path::new(folder), how, tell, by_itself, json, home, owned);
    }
    let (began, progress) = (Instant::now(), Progress::default());
    let walked = match walk(&root, &how, &progress, &mut || {}) {
        Ok(walked) => walked,
        Err(Fail::NotThere) => return failed(json, "There's no such drive or folder.", r"Check the path and run it again: --scan C:\ --out FOLDER"),
        Err(Fail::Unreadable(code)) => return failed(json, &format!("Windows won't let that folder be read (error {code})."), "Run it on a folder this account can open."),
        Err(Fail::Stopped) => return failed(json, "It was stopped.", "Run it again."),
    };
    let (seconds, worked) = (began.elapsed().as_secs_f64(), processor_seconds());
    let tree = &walked.tree;
    let volume = walked.volume.as_deref();
    let scope = if volume.is_some() { "volume" } else if whole_drive(&root) { "unverified" } else { "folder" };
    let usage = volume.and_then(|root| Usage::read(&HSTRING::from(root)));
    let space = usage.as_ref().map(Usage::space);
    let used = usage.map(|info| info.used);
    let own = volume.map(windows_own).unwrap_or_default();
    let counted = tree.bytes(0);
    let denied = tree.denied;
    let other_unread = tree.unread - denied;
    let skipped = walked.skipped_reparse;
    let (mut snapshot, mut kept) = (None, None);
    if let Some(folder) = out.as_deref().map(Path::new) {
        let saving = Instant::now();
        let mut save = || -> std::io::Result<()> {
            let _pins = saved::pin(folder, true)?;
            // The same lock a refresh takes, so two never write there at once.
            let _held = keep::hold(folder)?;
            let when = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
            kept = Some(saved::save(folder, &root, tree, when, (seconds * 1000.0) as u64)?);
            Biggest { when, ..walked.big.clone() }.save(folder, &root)?;
            // What the Storage page reads. It's only ever of a whole drive.
            if volume.is_some() && whole_drive(&root) {
                let (day, time) = Day::now();
                let file = folder.join(scan::name_for(&root, day));
                saved::write_private(&file, scan::write_with_usage(tree, seconds, space, &format!("{} {time}", day.dashed()), used, own, walked.link_unverified as u64).as_bytes())?;
                snapshot = Some(file);
            }
            Ok(())
        };
        if let Err(error) = save() {
            return failed(json, &format!("The scan finished and couldn't be saved: {error}."), "Check that --out names a folder this account can write to, and run it again.");
        }
        if !json {
            println!("Saved in {:.1} s.", saving.elapsed().as_secs_f64());
        }
    }
    let (private, working) = peak_memory();
    let exit = if tree.unread > 0 { UNREAD } else { DONE };
    // Both sides of this were measured. The estimates are kept apart from it.
    let comparison = used.map(|n| compare_space(n, counted));
    let left = comparison.map(|(unaccounted, _, _)| unaccounted.saturating_sub(own.all()));
    let left_percent = used.zip(left).filter(|(used, _)| *used > 0).map(|(used, left)| left as f64 / used as f64 * 100.0);
    let difference = comparison.and_then(|(_, _, percent)| percent);
    if list_unread {
        tree.unread_paths().iter().for_each(|path| eprintln!("{path}"));
    }
    if json {
        let path = |file: &Option<std::path::PathBuf>| file.as_ref().map_or("null".into(), |f| quoted(&f.to_string_lossy()));
        let number = |n: Option<u64>| n.map_or("null".into(), |n| n.to_string());
        println!(
            "{{\"finished\":true,\"exit\":{exit},\"root\":{},\"seconds\":{seconds:.2},\"processor_seconds\":{worked:.2},\"files\":{},\"folders\":{},\"scope\":\"{scope}\",\"bytes\":{counted},\"counted_allocation_bytes\":{counted},\"unread\":{},\"access_denied_folders\":{denied},\"other_unread_folders\":{other_unread},\"skipped_reparse_entries\":{skipped},\"names_not_counted_again\":{},\"hard_links_counted_once\":{},\"link_allocation_conflicts\":{},\"link_allocations_unverified\":{},\"windows_used_bytes\":{},\"file_table_bytes\":{},\"change_journal_bytes\":{},\"folder_list_bytes\":{},\"difference_percent\":{},\"unaccounted_bytes\":{},\"scan_excess_bytes\":{},\"estimated_unexplained_bytes\":{},\"estimated_unexplained_percent\":{},\"threads\":{},\"hard_disk\":{},\"administrator\":{administrator},\"peak_private_bytes\":{private},\"peak_working_set_bytes\":{working},\"tree_bytes\":{},\"snapshot\":{},\"saved\":{}}}",
            quoted(&root),
            tree.files(0),
            tree.folders,
            tree.unread,
            tree.linked,
            walked.links_once,
            walked.link_conflicts,
            walked.link_unverified,
            number(used),
            number(Some(own.table).filter(|n| *n > 0)),
            number(Some(own.journal).filter(|n| *n > 0)),
            walked.lists,
            difference.map_or("null".into(), |n| format!("{n:.3}")),
            number(comparison.map(|(unaccounted, _, _)| unaccounted)),
            number(comparison.map(|(_, excess, _)| excess)),
            number(left),
            left_percent.map_or("null".into(), |n| format!("{n:.3}")),
            walked.threads,
            walked.hard_disk.map_or("null".into(), |h| h.to_string()),
            tree.memory(),
            path(&snapshot),
            path(&kept),
        );
    } else {
        let exact = |bytes: u64| {
            let size = super::as_windows_says(bytes);
            if bytes < 1024 { size } else { format!("{size} ({bytes} bytes)") }
        };
        println!("{root}: Counted {} allocated to {} files in {} folders, in {seconds:.1} s on {} threads.", exact(counted), tree.files(0), tree.folders, walked.threads);
        if let (Some(used), Some((unaccounted, excess, _))) = (used, comparison) {
            println!("Windows reported {} used on this volume at scan end.", exact(used));
            if unaccounted > 0 {
                println!("Unaccounted space: {}, which is {:.2}% of the used space.", exact(unaccounted), difference.unwrap_or(0.0));
            } else if excess > 0 {
                println!("The scan found {} more than Windows says is used.", exact(excess));
            } else {
                println!("The scan counted the same number of bytes.");
            }
            if own.table > 0 {
                println!("Of that, Windows' file table takes about {}, and its list of changes about {}. Both are estimates.", super::as_windows_says(own.table), super::as_windows_says(own.journal));
                println!("That leaves about {} without a reason, which is {:.2}% of the used space.", super::as_windows_says(left.unwrap_or(0)), left_percent.unwrap_or(0.0));
            }
            println!("Of what's in the folders, {} is the folders' own lists of names.", super::as_windows_says(walked.lists));
        } else if scope == "folder" {
            println!("Folder scan only. Whole-volume usage wasn't compared.");
        } else {
            println!("Whole-volume usage couldn't be verified. No comparison is available.");
        }
        if tree.unread > 0 {
            println!("Incomplete folders: {}. Access denied: {denied}. Other read errors: {other_unread}. Add --unread to list them.", tree.unread);
        }
        if skipped > 0 {
            println!("Skipped links or other reparse entries: {skipped}.");
        }
        if walked.link_conflicts > 0 {
            println!("Files with conflicting hard link sizes: {}. Sizes confirmed by Windows: {}. Still using directory entries: {}.", walked.link_conflicts, walked.link_conflicts - walked.link_unverified, walked.link_unverified);
        }
        if walked.links_once {
            println!("{} names weren't counted again, because their file was counted under another name.", tree.linked);
        } else {
            println!("Hard links couldn't be checked. Multiple names may count the same allocation more than once.");
        }
    }
    exit
}

/// Where a drive is read, when that isn't where it is: a test has a folder that stands in for each.
fn stand_in(root: &str) -> Option<String> {
    match Drive::here().of(root) {
        Drive::StandIn(folder) => Some(folder.to_string_lossy().into_owned()),
        _ => None,
    }
}

/// `--refresh`. See `keep`.
fn up_to_date(root: &str, folder: &Path, mut how: How, tell: bool, by_itself: bool, json: bool, home: Option<&Path>, owned: bool) -> i32 {
    // It gives way in either case. In the background its reading does too.
    (how.spare, how.quiet) = (how.quiet, true);
    let place = stand_in(root);
    if place.is_some() {
        how.called = Some(root.to_string());
    }
    let began = Instant::now();
    let hear = |files: u64| if tell { keep::say(&format!("files {files}")) };
    // A laptop that's unplugged halfway finishes. Starting on battery is what's put off.
    let first = Cell::new(if by_itself { keep::on_battery() } else { None });
    let closed = owned.then(keep::owner_closed);
    let busy = || {
        if closed.as_ref().is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed)) { return true; }
        first.set(first.get().or_else(keep::something_else_first));
        first.get().is_some()
    };
    let ended = keep::Job { folder, root: place.as_deref().unwrap_or(root), how, by_itself, busy: &busy, tell: &hear }.run_for(home);
    let (took, worked, (private, working)) = (began.elapsed().as_secs_f64(), processor_seconds(), peak_memory());
    let (way, why, folders, words) = match &ended {
        Ended::Changes(n) => ("changes", None, *n, format!("Read the {n} folders that had changed, in {took:.1} s.")),
        Ended::Whole(why) => {
            let (why, words) = why.as_ref().map(reason).unwrap_or(("first", "There was no scan to go on from."));
            ("whole", Some(why), 0, format!("Read the whole drive, in {took:.1} s. {words}"))
        }
        Ended::Fresh => ("fresh", None, 0, "What's there is new enough. Nothing was read.".into()),
        Ended::Busy => {
            if tell {
                keep::say(&format!("later {}", first.get().unwrap_or("Something else needed the PC, so the scan stopped.")));
            }
            if json {
                keep::say(&format!("{{\"finished\":false,\"exit\":{},\"error\":\"Something else had to go first.\",\"next\":\"Run it again later.\"}}", keep::BUSY));
            }
            return keep::BUSY;
        }
        Ended::Failed(why) => {
            if tell {
                keep::say(&format!("failed {why}"));
            }
            return failed(json, why, "Check the drive and the folder after --out, and run it again.");
        }
    };
    // What the page would say about it, from what was saved.
    let scan = latest::front(folder, root).and_then(|front| scan::read_latest(&front.text));
    let unread = scan.as_ref().and_then(|s| s.unread).unwrap_or(0);
    let denied = scan.as_ref().and_then(|s| s.coverage.as_ref()).map_or(0, |c| c.denied);
    let exit = if unread > 0 { UNREAD } else { DONE };
    if json {
        let why = why.map_or("null".into(), quoted);
        keep::say(&format!("{{\"finished\":true,\"exit\":{exit},\"read\":\"{way}\",\"why\":{why},\"unread\":{unread},\"access_denied_folders\":{denied},\"folders_read\":{folders},\"seconds\":{took:.2},\"processor_seconds\":{worked:.2},\"peak_private_bytes\":{private},\"peak_working_set_bytes\":{working}}}"));
    } else if !tell {
        keep::say(&words);
        if unread > 0 {
            keep::say(&format!("Incomplete folders: {unread}. Access denied: {denied}."));
        }
    }
    exit
}

/// Why the whole drive was read, in one word for a program and in a sentence for a person.
fn reason(why: &Whole) -> (&'static str, &'static str) {
    match why {
        Whole::Lost => ("lost", "Windows no longer had the list of what changed."),
        Whole::TooMuch => ("too_much", "Too much had changed to read only that."),
        Whole::NoNext => ("biggest", "Too many of the biggest files had gone."),
        Whole::Access => ("access", "A folder that couldn't be read before can be now, or the other way round."),
        Whole::Unsure => ("unsure", "Windows wouldn't say everything about a file with several names."),
        Whole::Damaged => ("damaged", "The last scan's file was damaged."),
        Whole::OtherDrive => ("other_drive", "The last scan was of another drive."),
        Whole::Clock => ("clock", "The last scan's date was in the future."),
        Whole::Old => ("old", "It had been four weeks since the whole drive was read."),
        Whole::Top(_) | Whole::Stopped => ("other", "It couldn't go on from the last scan."),
    }
}

/// (Unaccounted bytes, excess scanned bytes, signed difference as a percentage of Windows usage.)
fn compare_space(used: u64, scanned: u64) -> (u64, u64, Option<f64>) {
    let unaccounted = used.saturating_sub(scanned);
    let excess = scanned.saturating_sub(used);
    let percent = (used > 0).then(|| (unaccounted as f64 - excess as f64) / used as f64 * 100.0);
    (unaccounted, excess, percent)
}

#[cfg(test)]
mod tests {
    use super::super::walk::tests::made;
    use super::*;

    #[test]
    fn the_command_saves_and_says_how_it_went() {
        let made = made("run");
        let out = made.root.join("saved here");
        let args = |more: &[&str]| -> Vec<String> { [made.root.to_str().unwrap(), "--json"].iter().chain(more).map(|a| a.to_string()).collect() };
        // The made-up tree has a folder nobody may read, so it ends as "some folders unread".
        assert_eq!(run(&args(&["--out", out.to_str().unwrap(), "--threads", "3"]), Vec::new), UNREAD);
        let back = saved::load(&out, made.root.to_str().unwrap()).unwrap();
        assert_eq!((back.tree.unread, back.tree.linked, back.tree.files(0)), (1, 3, 7));
        // Not C:, so there's no snapshot for the page. The whole scan and its biggest files are all there is.
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 2);
        let big = super::super::big::load(&out, made.root.to_str().unwrap()).unwrap();
        // One of the seven files is empty, so it's no big file.
        assert_eq!((big.files.len(), big.files[0].bytes, big.when), (6, 131072, back.when));
        // A folder that reads whole ends as "done", and nothing is written without --out.
        assert_eq!(run(&[made.root.join("a").to_str().unwrap().to_string()], Vec::new), DONE);
        assert_eq!(run(&[made.root.join("gone").to_str().unwrap().to_string(), "--json".to_string()], Vec::new), FAILED);
        assert_eq!(quoted("C:\\a \"b\"\n"), r#""C:\\a \"b\"\u000a""#);
        assert!(peak_memory().0 > 0 && processor_seconds() > 0.0);
    }

    #[test]
    fn help_and_invalid_arguments_do_not_look_up_installed_apps() {
        let known = || panic!("looked up installed apps before accepting the arguments");
        let args = |args: &[&str]| args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        assert_eq!(run(&args(&["--help"]), known), DONE);
        assert_eq!(run(&args(&["--json"]), known), WRONG_USE);
        assert_eq!(run(&args(&["Example", "--no-such-switch"]), known), WRONG_USE);
        for wrong in [&["C:\\", "--refresh"][..], &["Example", "--refresh", "--out", "x"], &["C:\\", "--tell"], &["C:\\", "--by-itself"], &["C:\\", "--refresh", "--out", "x", "--unread"]] {
            assert_eq!(run(&args(wrong), known), WRONG_USE);
        }
    }

    #[test]
    fn compare_windows_usage_only_for_whole_drives() {
        assert!(whole_drive(r"C:\") && whole_drive("d:"));
        assert!(!whole_drive("ab") && !whole_drive("..") && !whole_drive(r"C:\a"));
    }

    #[test]
    fn usage_ignores_caller_quotas_and_does_not_count_reserved_units_as_used() {
        use windows::Win32::Storage::FileSystem::DISK_SPACE_INFORMATION;
        let mut info = DISK_SPACE_INFORMATION {
            BytesPerSector: 512, SectorsPerAllocationUnit: 8,
            ActualTotalAllocationUnits: 1000, ActualAvailableAllocationUnits: 300,
            CallerTotalAllocationUnits: 100, CallerAvailableAllocationUnits: 10,
            UsedAllocationUnits: 650, TotalReservedAllocationUnits: 50,
            ..Default::default()
        };
        let usage = Usage::from_units(&info).unwrap();
        assert_eq!((usage.total, usage.free, usage.used), (4096000, 1228800, 2662400));
        assert_eq!(compare_space(usage.used, 2662401), (0, 1, Some(-1.0 / 2662400.0 * 100.0)));
        info.UsedAllocationUnits = 701;
        assert!(Usage::from_units(&info).is_none());
        info.ActualTotalAllocationUnits = u64::MAX;
        assert!(Usage::from_units(&info).is_none());
        info.BytesPerSector = 0;
        assert!(Usage::from_units(&info).is_none());
    }

    #[test]
    fn command_distinguishes_partial_folder_results_from_volume_usage() {
        let made = made("scan-coverage");
        let path = made.root.to_str().unwrap().to_owned();
        assert_eq!(run(&[path.clone(), "--json".into()], Vec::new), UNREAD);
        assert_eq!(run(&[path], Vec::new), UNREAD);
    }

    #[test]
    fn comparison_reports_both_directions_and_keeps_exact_bytes() {
        assert_eq!(compare_space(1000, 750), (250, 0, Some(25.0)));
        assert_eq!(compare_space(1000, 1250), (0, 250, Some(-25.0)));
        assert_eq!(compare_space(800, 800), (0, 0, Some(0.0)));
        assert_eq!(compare_space(0, 0), (0, 0, None));
        assert_eq!(compare_space(0, 11), (0, 11, None));
        let (missing, excess, percent) = compare_space(u64::MAX, u64::MAX - 1);
        assert_eq!((missing, excess), (1, 0));
        assert!(percent.unwrap() > 0.0);
    }
}
