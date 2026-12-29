//! Failure cases from the Storage review. Every path and junction is inside this test's own tree.
use super::{*, saved::tests::scratch, tree::{Builder, NONE, none}, walk::{How, Progress, walk}};
use std::fs;

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) { fs::remove_dir_all(&self.0).unwrap(); }
}
impl Fixture {
    fn junction(&self) -> (PathBuf, PathBuf) {
        use std::os::windows::process::CommandExt;
        let outside = self.0.join("outside");
        let link = self.0.join("storage");
        fs::create_dir(&outside).unwrap();
        let made = std::process::Command::new("cmd").args(["/d", "/c", "mklink", "/J"]).arg(&link).arg(&outside)
            .creation_flags(0x08000000).output().unwrap();
        assert!(made.status.success());
        assert_eq!(fs::canonicalize(&link).unwrap(), fs::canonicalize(&outside).unwrap());
        (link, outside)
    }
}

#[test]
fn busy_scan_never_sweeps_a_redirected_folder() {
    let f = Fixture(scratch("review-busy"));
    let (folder, outside) = f.junction();
    let marker = outside.join("memo.0123456789abcdef.writing");
    fs::write(&marker, []).unwrap();
    let job = keep::Job { folder: &folder, root: "unused", how: How::default(), by_itself: true, busy: &|| true, tell: &|_| () };
    let _ = job.run();
    assert!(marker.exists());
    assert!(keep::hold(&folder).is_err());
    assert!(saved::write_private(&folder.join("latest-c.rkl"), b"data").is_err());
    assert_eq!(fs::read_dir(outside).unwrap().count(), 1);
}

#[test]
fn a_foreign_marker_or_a_scan_prefix_alone_isnt_ours() {
    let f = Fixture(scratch("review-marker"));
    let marker = f.0.join("memo.0123456789abcdef.writing");
    fs::write(&marker, []).unwrap();
    saved::sweep(&f.0);
    assert!(marker.exists());
}

#[test]
fn a_fake_header_is_preserved() {
    let f = Fixture(scratch("review-header"));
    for (name, notes) in [("latest-c.rkl","RKL1 personal notes"), ("snapshot-2026-12-20.txt","RKL1 notes"), ("latest-d.rkl","== D:\\  (scanned in 1 s, 0 folders unread, notes")] {
        let path = f.0.join(name);
        fs::write(&path, notes).unwrap();
        saved::write_private(&path, b"new").unwrap();
        assert!(fs::read_dir(&f.0).unwrap().flatten().any(|p| fs::read(p.path()).unwrap() == notes.as_bytes()));
    }
}

#[test]
fn a_junction_is_skipped_even_as_the_start_of_look_inside() {
    let f = Fixture(scratch("review-junction"));
    let (link, outside) = f.junction();
    fs::create_dir(outside.join("deep")).unwrap();
    fs::write(outside.join("deep\\elsewhere.bin"), [1;8192]).unwrap();
    let read = |p: &Path| walk(p.to_str().unwrap(), &How { threads: Some(1), ..How::default() }, &Progress::default(), &mut || {});
    assert!(read(&link).is_err());
    assert!(read(&link.join("deep")).is_err());
    let parent = read(&f.0).unwrap();
    assert_eq!((parent.skipped_reparse, parent.tree.files(0)), (1, 1));
}

#[test]
fn disappearing_after_the_probe_is_an_error() {
    let f = Fixture(scratch("review-root"));
    let root = f.0.join("here");
    fs::create_dir(&root).unwrap();
    let mut moved = false;
    let result = walk(root.to_str().unwrap(), &How { threads: Some(1), ..How::default() }, &Progress::default(), &mut || {
        if !moved {
            fs::rename(&root, f.0.join("gone")).unwrap();
            moved = true;
        }
    });
    assert!(moved && result.is_err());
}

fn measured(n: f64, at: &str) -> Scan {
    let mut b = Builder::new(C);
    b.fill(0, [("old",0,0),("second",0,0)].into_iter(), none(), 0, 0);
    for node in [1,2] { b.fill(node, none(), none(), (GB*n) as u64, 1); }
    scan::read_latest(&scan::write_with_usage(&b.finish(|_| NONE), 1., None, at, None, scan::Own::default(), 0)).unwrap()
}

#[test]
fn crossing_the_listing_threshold_isnt_measured_growth_or_shrinkage() {
    let f = Fixture(scratch("review-cutoff"));
    for name in ["old","second"] { fs::create_dir(f.0.join(name)).unwrap(); }
    for (then, now) in [(0.44,0.46),(0.46,0.44)] {
        let mut page = Page::new(vec![measured(then,"2026-12-26 01:01"), measured(now,"2026-12-28 01:01")],vec![],None,Day::today());
        page.drive = Drive::StandIn(f.0.clone());
        let rows = page.changes(0);
        assert!(rows.iter().all(|r| r.unsure), "{rows:?}");
        assert!(page.biggest(Some(0)).iter().all(|r| r.unsure));
        assert!(page.saved_inside(C,0).unwrap().iter().all(|r| r.2.is_none()));
    }
}

#[test]
fn a_refused_changed_parent_cannot_be_reported_as_current() {
    let f = Fixture(scratch("review-parent"));
    let dir = f.0.join("dir");
    fs::create_dir(&dir).unwrap();
    let file = dir.join("file");
    let root = f.0.to_str().unwrap();
    let read = || walk(root, &How { threads: Some(1), ..How::default() }, &Progress::default(), &mut || {}).unwrap();
    fs::write(&file, [1;8192]).unwrap();
    let old = read();
    fs::write(&file, vec![1;65536]).unwrap();
    let now = read().tree.bytes(0);
    assert_ne!(old.tree.bytes(0), now);
    let place = walk::Place::of(root, &[]).unwrap();
    let ask = refresh::Ask::new(&place, root, &old.tree);
    let before = refresh::Before { tree: old.tree, big: old.big, several: old.several, mark: journal::Mark { list: 0, next: -2 } };
    match refresh::refresh(&ask, before, &mut || false) {
        Ok(after) => assert_eq!(after.tree.bytes(0), now),
        Err(reason) => assert_eq!(reason, refresh::Whole::Unsure),
    }
}

#[test]
fn an_initial_failure_must_not_become_a_refusal() {
    let f = Fixture(scratch("review-mixed-parent"));
    let place = walk::Place::of(f.0.to_str().unwrap(), &[]).unwrap();
    let drive = journal::Drive::open(&place.path).unwrap();
    let changes = drive.since(journal::Mark { list: 0, next: -3 }, 1).unwrap();
    assert_eq!(drive.changed_parent(*changes.inside.iter().next().unwrap()), Err(journal::Lookup::Unknown));
}

#[test]
fn oversized_text_history_never_becomes_a_successful_scan() {
    let f = Fixture(scratch("review-history-limit"));
    let day = Day::read("2026-12-28").unwrap();
    let path = f.0.join(scan::name_for(C, day));
    let text = format!("== C:\\  (scanned in 1 s, 0 folders unread, smaller folders 0.0 GB, loose files 1.0 GB)\n{}DONE 02:47\n", " ".repeat(16 << 20));
    fs::write(&path, text).unwrap();
    assert_eq!(scan::read_all(&f.0, C).unwrap(), (vec![], vec![day]));
}

#[test]
fn repeated_opens_wait_off_the_window_and_only_the_last_one_reads() {
    use std::{sync::mpsc::channel, time::Duration};
    let reads = HistoryReads::default();
    let (release, wait) = channel();
    let (done, heard) = channel();
    let ready = done.clone();
    let limit = Duration::from_secs(5);
    reads.replace(move || {
        ready.send(0).unwrap();
        wait.recv_timeout(limit).unwrap();
    });
    assert_eq!(heard.recv_timeout(limit), Ok(0));
    for n in 1..=100 {
        let done = done.clone();
        reads.replace(move || done.send(n).unwrap());
    }
    release.send(()).unwrap();
    assert_eq!(heard.recv_timeout(limit), Ok(100));
}

#[test]
fn busy_scan_never_makes_its_destination() {
    let f = Fixture(scratch("review-busy-new"));
    let folder = f.0.join("storage");
    let job = keep::Job { folder: &folder, root: "unused", how: How::default(), by_itself: true, busy: &|| true, tell: &|_| () };
    assert_eq!(job.run_for(Some(&f.0)), keep::Ended::Busy);
    assert!(!folder.exists());
}
