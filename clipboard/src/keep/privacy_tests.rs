use super::*;
use crate::board::{self, Board, Source, Taken};

mod saves;

struct Quiet;
impl Host for Quiet {
    fn log(&self, _: &str) {}
}

#[test]
fn opening_a_clean_history_does_not_flush_either_list() {
    let path = std::env::temp_dir().join(format!("rocker-clean-history-{}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let k = Keeper::start(&path, win::now, Arc::new(Quiet));
    k.change(|s| s.on = true);
    k.copied(copy("notes.exe"));
    k.finish();
    let before = k.with(|s| Ok(s.flushes)).unwrap();
    k.index().1.unwrap();
    k.finish();
    let after = k.with(|s| Ok(s.flushes)).unwrap();
    k.stop();
    fs::remove_dir_all(path).unwrap();
    assert_eq!(after, before);
}

// A regular file in place of the folder makes every store open fail before any Windows key calls.
fn offline(name: &str, test: impl FnOnce(&Keeper)) {
    let path = std::env::temp_dir().join(format!("rocker-clip-{name}-{}", std::process::id()));
    fs::File::create_new(&path).unwrap();
    let keeper = Keeper::start(&path, win::now, Arc::new(Quiet));
    keeper.finish();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| test(&keeper)));
    keeper.stop();
    fs::remove_file(path).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

fn copy(from: &str) -> Copied {
    Copied { what: What::Text { text: "field notes".into(), rich: [None, None] }, from: Some(from.into()), when: win::now() }
}

#[test]
fn a_failed_index_still_requests_expiry() {
    offline("failed-index", |k| {
        let (tx, rx) = channel();
        let old = std::mem::replace(&mut *lock(&k.asks), tx);
        let failed = k.index().1.is_err();
        *lock(&k.asks) = old;
        assert!(failed);
        assert!(matches!(rx.try_recv(), Ok(Ask::Look)));
    });
}

#[test]
fn both_clear_commands_cancel_reads_queued_jobs_and_disk_retries() {
    offline("clear", |k| {
        k.change(|s| s.on = true);
        for (all, shown) in [(false, false), (true, false), (false, true), (true, true)] {
            let stamp = k.begin().unwrap();
            let posted = win::uptime() as u32;
            k.copied(copy("notes.exe"));
            k.finish();
            assert_eq!(k.said().waiting, 1);
            // Even a failed disk clear must cancel older work in memory.
            let result = match (shown, all) {
                (true, _) => k.clear_shown(all, &[]),
                (_, true) => k.wipe(),
                _ => k.clear_unpinned(),
            };
            assert!(result.is_err());
            assert!(k.begin_update(Some(posted)).is_none());
            // A read that returns now, and a message delivered to keep after clear.
            k.enqueue(copy("notes.exe"), stamp, Apps::default());
            k.keep(Pending { copy: copy("notes.exe"), stamp, apps: Apps::default() });
            k.finish();
            assert_eq!(k.said().waiting, 0);
            assert!(k.settings().on);
            assert!(k.allows(k.begin().unwrap(), &Apps::default()));
        }
        k.change(|s| s.on = false);
        assert!(k.wipe().is_err());
        assert!(k.begin().is_none());
        assert!(k.said().unsaved);
    });
}

#[test]
fn blocked_settings_replacement_cannot_silently_restore_consent() {
    use std::os::windows::fs::OpenOptionsExt;

    let folder = std::env::temp_dir().join(format!("rocker-off-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    let file = folder.join("settings.txt");
    let new = file.with_extension("new");
    let off = file.with_extension("off");
    let mut settings = Settings::load(&file);
    settings.on = true;
    settings.ignore = board::programs("Notes");
    settings.keep = 1;
    settings.save(&file).unwrap();
    assert!(Settings::enabled_in(&folder));

    fs::create_dir(&new).unwrap();
    settings.on = false;
    settings.save(&file).unwrap();
    assert_eq!(Settings::load(&file), settings);
    fs::remove_dir(&new).unwrap();

    settings.on = true;
    settings.save(&file).unwrap();
    // Reading is allowed, replacing the destination is not.
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(&file).unwrap();
    settings.on = false;
    assert!(settings.save(&file).is_err());
    assert!(off.exists());
    assert!(!Settings::enabled_in(&folder));
    assert_eq!(Settings::load(&file), settings);
    drop(held);
    settings.save(&file).unwrap();
    assert!(!off.exists());
    assert!(!Settings::enabled_in(&folder));
    settings.on = true;
    settings.save(&file).unwrap();
    assert!(Settings::enabled_in(&folder));
    fs::remove_file(file).unwrap();
    fs::remove_dir(folder).unwrap();
}

#[test]
fn queued_copies_cannot_cross_an_off_on_cycle() {
    offline("queue", |k| {
        k.change(|s| s.on = true);
        let busy = lock(&k.store);
        k.copied(copy("explorer.exe"));
        k.change(|s| s.on = false);
        k.change(|s| s.on = true);
        drop(busy);
        k.finish();
        assert_eq!(k.said().waiting, 0);
        assert_eq!(*lock(&k.busy.0), 0);
    });
}

/// The tray asks on the thread that answers his keys and clicks, and a copy can take seconds to write on a busy disk.
#[test]
fn whether_its_on_never_waits_for_a_write() {
    offline("asked", |k| {
        for on in [true, false, true] {
            k.change(|s| s.on = on);
            // What saving a copy holds for as long as the disk takes.
            let writing = lock(&k.policy);
            let (say, hear) = std::sync::mpsc::channel();
            std::thread::scope(|s| {
                s.spawn(|| say.send(k.is_on()).unwrap());
                let heard = hear.recv_timeout(std::time::Duration::from_secs(5));
                drop(writing);
                assert_eq!(heard, Ok(on));
            });
        }
    });
}

#[test]
fn disabled_history_rejects_new_copies() {
    offline("off", |k| {
        k.copied(copy("explorer.exe"));
        k.finish();
        assert_eq!(k.said().waiting, 0);
    });
}

#[test]
fn disk_retries_respect_ignore_and_off() {
    offline("retry", |k| {
        k.change(|s| s.on = true);
        k.copied(copy("explorer.exe"));
        k.copied(copy("windowsterminal.exe"));
        k.finish();
        assert_eq!(k.said().waiting, 2);
        k.change(|s| s.ignore = crate::board::programs("WindowsTerminal"));
        k.finish();
        assert_eq!(k.said().waiting, 1);
        k.change(|s| s.on = false);
        k.finish();
        assert_eq!(k.said().waiting, 0);
    });
}

struct Delayed<'a>(&'a Keeper, &'static str);

impl Board for Delayed<'_> {
    fn has(&self, _: &str) -> bool { false }
    fn number(&self, _: &str) -> Option<u32> { unreachable!() }
    fn source(&self) -> Source {
        Source { owner: Some("explorer.exe".into()), front: Some("notes.exe".into()), title: String::new() }
    }
    fn page(&self) -> Option<String> {
        if self.1 == "page" {
            self.0.change(|s| s.ignore = board::programs("Notes"));
        }
        None
    }
    fn files(&self) -> Option<Vec<PathBuf>> {
        assert_ne!(self.1, "page");
        if self.1 == "files" {
            self.0.change(|s| s.ignore = board::programs("Explorer"));
        }
        None
    }
    fn text(&self) -> Option<String> {
        assert_eq!(self.1, "text");
        self.0.change(|s| s.ignore = board::programs("Notes"));
        self.0.change(|s| s.ignore.clear());
        Some("field notes".into())
    }
    fn rich(&self) -> [Option<Vec<u8>>; 2] { panic!("read rich text after revocation") }
    fn picture(&self) -> Option<Raw> { panic!("read picture after revocation") }
}

#[test]
fn changing_ignore_during_a_read_stops_later_formats() {
    offline("read", |k| {
        for stage in ["page", "files", "text"] {
            k.change(|s| { s.on = true; s.ignore.clear(); });
            let stamp = k.begin().unwrap();
            let apps = std::cell::OnceCell::new();
            let allowed = || apps.get().is_some_and(|a| k.allows(stamp, a));
            let result = board::take_checked(&Delayed(k, stage), win::now(), &[], &apps, &allowed);
            assert!(matches!(result, Taken::Skip(Why::Private)));
        }
    });
}

#[test]
fn temporary_foreground_exclusion_only_cancels_matching_pending_copies() {
    offline("front", |k| {
        k.change(|s| s.on = true);
        let stamp = k.begin().unwrap();
        let apps = || Apps::new(Some(Path::new("explorer.exe")), Some(Path::new("notes.exe")));
        let busy = lock(&k.store);
        k.enqueue(copy("explorer.exe"), stamp, apps());
        k.copied(copy("explorer.exe"));
        k.change(|s| s.ignore = board::programs("Notes"));
        k.change(|s| s.ignore.clear());
        k.change(|s| s.keep = 30);
        drop(busy);
        k.finish();
        assert_eq!(k.said().waiting, 1);
        assert!(!k.allows(stamp, &apps()));
        assert!(k.allows(k.begin().unwrap(), &apps()));
        assert!(lock(&k.waiting).front().unwrap().apps.private(&board::programs("Explorer")));
        assert!(!lock(&k.waiting).front().unwrap().apps.private(&board::programs("Notes")));
    });
}
