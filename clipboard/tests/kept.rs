//! Clipboard privacy checks with a fake clipboard and synthetic credentials.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use desk_clipboard::board::*;
use desk_clipboard::keep::{DAY, Keeper};
use desk_clipboard::store::{Kind, Part};
use desk_clipboard::{Host, picture, win};

#[derive(Default)]
struct Log(Mutex<Vec<String>>);
impl Host for Log {
    fn log(&self, line: &str) {
        self.0.lock().unwrap().push(line.into());
    }
}

#[derive(Default)]
struct Fake {
    marks: Vec<(&'static str, Option<u32>)>,
    from: Source,
    page: Option<String>,
    text: Option<String>,
    html: bool,
    files: Option<Vec<PathBuf>>,
    dib: Option<Vec<u8>>,
    /// What was read, in order.
    read: RefCell<Vec<&'static str>>,
}

impl Board for Fake {
    fn has(&self, name: &str) -> bool {
        self.marks.iter().any(|m| m.0 == name)
    }
    fn number(&self, name: &str) -> Option<u32> {
        self.marks.iter().find(|m| m.0 == name)?.1
    }
    fn source(&self) -> Source {
        self.read.borrow_mut().push("source");
        self.from.clone()
    }
    fn page(&self) -> Option<String> {
        self.read.borrow_mut().push("page");
        self.page.clone()
    }
    fn files(&self) -> Option<Vec<PathBuf>> {
        self.read.borrow_mut().push("files");
        self.files.clone()
    }
    fn text(&self) -> Option<String> {
        self.read.borrow_mut().push("text");
        self.text.clone()
    }
    fn picture(&self) -> Option<Raw> {
        self.read.borrow_mut().push("picture");
        self.dib.clone().map(Raw::Dib)
    }
    fn rich(&self) -> [Option<Vec<u8>>; 2] {
        [self.html.then(|| b"<span>Selection</span>".to_vec()), None]
    }
}

fn path(p: &str) -> Option<PathBuf> {
    Some(p.into())
}
fn source(owner: Option<&str>, front: &str, title: &str) -> Source {
    Source { owner: owner.map(PathBuf::from), front: path(front), title: title.into() }
}
const FIREFOX: &str = r"C:\Program Files\Mozilla Firefox\firefox.exe";
const CHROME: &str = r"C:\Program Files\Google\Chrome\Application\chrome.exe";

// Repeated filler tests the prefix and length rules independently of randomness.
// The bearer segments deliberately contain no encoded JSON and no signature.
fn synthetic_github(length: usize) -> String {
    format!("ghp_{}", "X".repeat(length))
}

fn synthetic_bearer(header: usize, body: usize, signature: usize) -> String {
    let field = |length: usize| format!("eyJ{}", "x".repeat(length - 3));
    format!("Bearer {}.{}.{}", field(header), field(body), "z".repeat(signature))
}

#[test]
fn token_length_boundaries_in_a_sentence() {
    for (text, hide) in [
        (synthetic_github(29), false),
        (synthetic_github(30), true),
        (synthetic_github(36), true),
        (synthetic_bearer(9, 10, 10), false),
        (synthetic_bearer(10, 9, 10), false),
        (synthetic_bearer(10, 10, 9), false),
        (synthetic_bearer(10, 10, 10), true),
        (synthetic_bearer(20, 24, 23), true),
    ] {
        let copy = Fake { text: Some(format!("Example {text} here")), ..Default::default() };
        match take(&copy, 0) {
            Taken::Skip(Why::Secret) => assert!(hide, "short example was dropped"),
            Taken::Keep(_) => assert!(!hide, "token shape was kept"),
            _ => panic!("the copy did not reach the content filter"),
        }
    }
}

/// Forty invented secrets, each with the way it reaches the clipboard. Half of them are plain words, so only the mark
/// or the source can catch those.
fn secrets() -> Vec<(&'static str, Fake)> {
    let text = |t: &str| Some(t.to_owned());
    let marked = |t: &str, marks: &[(&'static str, Option<u32>)]| Fake { text: text(t), marks: marks.to_vec(), from: source(Some(FIREFOX), FIREFOX, "A page"), ..Default::default() };
    let made = |t: &str, from: Source| Fake { text: text(t), from, ..Default::default() };
    let paged = |t: &str, page: &str| Fake { text: text(t), page: Some(page.into()), from: source(Some(CHROME), CHROME, "A page"), ..Default::default() };
    let plain = |t: &str| made(t, source(Some(FIREFOX), FIREFOX, "A page — Mozilla Firefox"));
    let proton = r"D:\FixtureApps\ProtonPass\app-1.37.0\ProtonPass.exe";
    let bitwarden = r"D:\FixtureApps\Bitwarden\Bitwarden.exe";
    vec![
        ("Microsoft's exclude mark", marked("bluebird", &[(NEVER[0], Some(0))])),
        ("the exclude mark with nothing in it", marked("sunny morning", &[(NEVER[0], None)])),
        ("the older mark", marked("grandma's cat", &[(NEVER[1], None)])),
        ("history set to 0", marked("mountain", &[(ZERO[0], Some(0))])),
        ("history that can't be read", marked("riverside", &[(ZERO[0], None)])),
        ("cloud set to 0", marked("november", &[(ZERO[1], Some(0))])),
        ("cloud that can't be read", marked("fluffy2019", &[(ZERO[1], None)])),
        ("Firefox in a private window: all three", marked("letmein", &[(ZERO[1], Some(0)), (ZERO[0], Some(0)), (NEVER[0], Some(0))])),
        ("Chrome incognito, and Bitwarden's app: both numbers", marked("porcupine", &[(ZERO[0], Some(0)), (ZERO[1], Some(0))])),
        ("history allowed, but excluded", marked("open sesame", &[(ZERO[0], Some(1)), (NEVER[0], None)])),
        ("history allowed, cloud not", marked("dragon", &[(ZERO[0], Some(1)), (ZERO[1], Some(0))])),
        ("the Proton Pass app", made("blue horse", source(Some(proton), proton, "Proton Pass"))),
        ("Proton Pass, which owns nothing", made("green horse", source(None, proton, "Proton Pass"))),
        ("the Bitwarden app", made("red horse", source(Some(bitwarden), bitwarden, "Bitwarden"))),
        ("Bitwarden, which owns nothing", made("old horse", source(None, bitwarden, "Bitwarden"))),
        ("Bitwarden behind another window", made("wild horse", source(Some(bitwarden), FIREFOX, "A page"))),
        ("Bitwarden in capitals", made("slow horse", source(Some(r"D:\BITWARDEN.EXE"), FIREFOX, "A page"))),
        ("KeePass", made("fast horse", source(Some(r"C:\Apps\KeePass.exe"), FIREFOX, "A page"))),
        ("KeePassXC", made("tall horse", source(Some(r"C:\Apps\KeePassXC.exe"), FIREFOX, "A page"))),
        ("1Password", made("small horse", source(Some(r"C:\Apps\1Password.exe"), FIREFOX, "A page"))),
        ("an unmarked private Firefox window", made("quiet horse", source(Some(FIREFOX), FIREFOX, "A page — Mozilla Firefox Private Browsing"))),
        ("Proton Pass in Chrome", paged("round horse", "chrome-extension://ghmbeldphafepmbegfdlkpapadhbakde/popup.html")),
        ("Proton Pass in Edge", paged("square horse", "chrome-extension://gcllgfdnfnllodcaambdaknbipemelie/popup.html")),
        ("Bitwarden in Chrome", paged("short horse", "chrome-extension://nngceckbapebfimnlniiiahkandclblb/popup/index.html")),
        ("Bitwarden in Edge", paged("long horse", "chrome-extension://jbkfoedolllekgbhcbcoahefnbanhhlh/popup/index.html")),
        ("a made-up password", plain("hT7vQz2mWk9RbN")),
        ("with marks in it", plain("xK9#mP2$vL5n!w")),
        ("with a space after it", plain(" 9vTq&Lz3xWd8 \r\n")),
        ("small letters and digits", plain("k3v9x2m4q7w1")),
        ("a changed word", plain("P@ssw0rd!")),
        ("a GitHub key", plain(&synthetic_github(36))),
        ("a key in a settings file", plain("NAME=desk\nOPENAI=sk-proj-9fK2mVx7QwLs4TzRb8NcYh3J\nPORT=80")),
        ("the AWS documentation example ID", plain("AKIAIOSFODNN7EXAMPLE")),
        ("a signed token", plain(&synthetic_bearer(20, 24, 23))),
        ("a private key", plain("-----BEGIN OPENSSH PRIVATE KEY-----\nbm90IGEga2V5\n-----END OPENSSH PRIVATE KEY-----")),
        ("a password in a link", plain("postgres://desk:n0tReal@localhost:5432/clips")),
        ("a sign-in code's seed", plain("JBSWY3DPEHPK3PXPKRSXG5A")),
        ("a seed in a link", plain("otpauth://totp/Desk:me?secret=JBSWY3DPEHPK3PXP&issuer=Desk")),
        ("a long key in hex", plain("5f2b8c9d1e7a4036b8d2f1c5e9a70b3d5f2b8c9d1e7a4036b8d2f1c5e9a70b3d")),
        ("written down with its name", plain("Wifi\nPassword: Fluffy2019")),
    ]
}

struct Kept {
    keeper: Arc<Keeper>,
    log: Arc<Log>,
    folder: PathBuf,
}

impl Kept {
    fn new(name: &str, clock: fn() -> u64) -> Kept {
        let folder = std::env::temp_dir().join(format!("desk-clips-kept-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let log = Arc::new(Log::default());
        Kept { keeper: Keeper::start(&folder, clock, log.clone()), log, folder }
    }
    fn copy(&self, b: &Fake, when: u64) {
        match take(b, when) {
            Taken::Keep(c) => self.keeper.copied(c),
            Taken::Skip(why) => self.keeper.skipped(why),
            Taken::Nothing => {}
        }
    }
    fn texts(&self) -> Vec<String> {
        self.keeper.finish();
        self.keeper.read().unwrap().into_iter().map(|(_, _, h)| h.text).collect()
    }
}
impl Drop for Kept {
    fn drop(&mut self) {
        self.keeper.stop();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn none_of_forty_secrets_is_saved_and_everything_ordinary_is() {
    let k = Kept::new("secrets", win::now);
    k.keeper.change(|s| s.on = true);
    let all = secrets();
    assert_eq!(all.len(), 40);
    // These are ordinary page selections. Plain Firefox writes are covered separately below.
    let ordinary = |t: &str| Fake { text: Some(t.into()), html: true, from: source(Some(FIREFOX), FIREFOX, "A page — Mozilla Firefox"), ..Default::default() };
    // An ordinary copy between each two secrets, so nothing carries over from one to the next.
    let words = [
        "https://slint.dev/docs", "The panel opens in under 50 ms.", "#FF9A2E", "cargo build --release", "Kitchen shelf: 82 cm wide", "Thanks, Tuesday works for me.",
        "28d50498ca03c186e17d05f88bdd6fe837d08ab2", "someone@example.com", "getElementById", "1240", "+44 20 7946 0958", "3f2504e0-4f89-11d3-9a0c-0305e82c3301",
        "https://github.com/slint-ui/slint/blob/master/README.md?plain=1#L12", "שלום לכולם", "👍🏽 done", "=SUM(B2:B14)", "The password field is too narrow.", "RTX 4090",
        "KB5034441", "report-Q3-2026-v2.docx", "x86_64-pc-windows-msvc", "npm run build", "SELECT * FROM clips WHERE pinned = 1;", "let token = next_token();",
        "2026-12-26T05:33:00Z", "C:\\Users\\Public\\Pictures", "correct-horse-battery-staple", "v1.19.1", "0x80070005", "{ \"on\": true, \"keep\": 7 }",
        "iPhone 17 Pro", "WM_CLIPBOARDUPDATE", "Dr. Smith, 14:30", "1Z999AA10123456784", "sample-app/text/src/lib.rs", "ISBN 978-0-13-468599-1", "$1,299.00", "a", "DESKTOP-4F7QK2L",
        "Read what a password manager marks, then skip it.",
    ];
    assert_eq!(words.len(), 40);
    for ((_, secret), word) in all.iter().zip(words) {
        k.copy(secret, win::now());
        k.copy(&ordinary(word), win::now());
    }
    let kept = k.texts();
    for (name, s) in &all {
        let t = s.text.as_deref().unwrap();
        assert!(!kept.iter().any(|x| x.contains(t.trim())), "{name} was saved");
    }
    assert_eq!(kept, words, "something ordinary is missing");
    assert_eq!(k.keeper.said().skipped, 40);
    let log = k.log.0.lock().unwrap();
    assert!(log.is_empty(), "{log:?}");
}

#[test]
fn a_marked_copy_is_never_read() {
    for (name, b) in secrets().iter().take(11) {
        assert!(matches!(take(b, 0), Taken::Skip(Why::Private)), "{name}");
        assert!(b.read.borrow().is_empty(), "{name}: {:?} was read", b.read.borrow());
    }
    for (name, b) in secrets().iter().skip(11).take(14) {
        assert!(matches!(take(b, 0), Taken::Skip(Why::Private)), "{name}");
        assert!(!b.read.borrow().iter().any(|r| ["text", "files", "picture"].contains(r)), "{name}: {:?}", b.read.borrow());
    }
    // Allowed by both numbers is ordinary, and our own is left alone.
    let b = Fake { marks: vec![(ZERO[0], Some(1)), (ZERO[1], Some(1))], text: Some("yes".into()), ..Default::default() };
    assert!(matches!(take(&b, 0), Taken::Keep(_)));
    let b = Fake { marks: vec![(OURS, None)], text: Some("yes".into()), ..Default::default() };
    assert!(matches!(take(&b, 0), Taken::Nothing));
}

#[test]
fn ignored_programs_are_never_read_from() {
    let notes = r"C:\Apps\Notes\Notes.exe";
    let from_notes = || Fake { text: Some("blue horse".into()), from: source(Some(notes), FIREFOX, "A page"), ..Default::default() };
    assert!(matches!(take(&from_notes(), 0), Taken::Keep(_)), "a source with no exclusion is eligible for history");
    assert_eq!(programs(r#"Notes; C:\Tools\Vault.EXE, "signal" ;;"#), ["notes.exe", "vault.exe", "signal.exe"]);
    let b = from_notes();
    assert!(matches!(take_from(&b, 0, &programs("notes")), Taken::Skip(Why::Private)));
    assert!(!b.read.borrow().iter().any(|r| ["text", "files", "picture"].contains(r)), "{:?} was read", b.read.borrow());
    // The window in front counts too, as it does for a password manager.
    let in_front = Fake { text: Some("blue horse".into()), from: source(None, notes, "Notes"), ..Default::default() };
    assert!(matches!(take_from(&in_front, 0, &programs("notes.exe")), Taken::Skip(Why::Private)));
    assert!(matches!(take_from(&from_notes(), 0, &programs("other.exe")), Taken::Keep(_)));

    // Changing another setting preserves the configured ignore list.
    let k = Kept::new("ignore", win::now);
    assert!(k.keeper.settings().ignore.is_empty());
    k.keeper.stop();
    std::fs::write(k.folder.join("settings.txt"), "on=1\nkeep=7\nignore=Notes; vault.exe\n").unwrap();
    let again = Keeper::start(&k.folder, win::now, k.log.clone());
    assert_eq!(again.settings().ignore, ["notes.exe", "vault.exe"]);
    again.change(|s| s.keep = 30);
    again.stop();
    let again = Keeper::start(&k.folder, win::now, k.log.clone());
    assert_eq!((again.settings().keep, again.settings().ignore), (30, vec!["notes.exe".to_owned(), "vault.exe".to_owned()]));
    again.stop();
}

#[test]
fn browser_managers_and_dotted_program_names_skip_payloads() {
    for id in ["aeblfdkhhhdcdjpifhhbdiojplfjncoa", "dppgmdbiimibapkepcbdbmkaabgiofem"] {
        let page = format!("chrome-extension://{id}/popup.html");
        let copy = Fake { page: Some(page), text: Some("meeting notes".into()), ..Default::default() };
        assert!(matches!(take(&copy, 0), Taken::Skip(Why::Private)));
        assert_eq!(*copy.read.borrow(), ["source", "page"]);
    }
    let ignore = programs("Example.Vault");
    let copy = |front| Fake { from: source(Some(CHROME), front, ""), text: Some("meeting notes".into()), ..Default::default() };
    let blocked = copy(r"C:\Apps\Example.Vault.exe");
    assert!(matches!(take_from(&blocked, 0, &ignore), Taken::Skip(Why::Private)));
    assert_eq!(*blocked.read.borrow(), ["source"]);
    assert!(matches!(take_from(&copy("Example.Vault.Tools.exe"), 0, &ignore), Taken::Keep(_)));
}

#[test]
fn explicit_numeric_credentials_and_json_literals_are_private() {
    for value in [
        "Password: 271828", "Passphrase = '31415926'", "Recovery code: 123-456",
        r#"{"password":"maple orchard lantern"}"#, r#"{"user":"demo", "passwd":"cloudberry"}"#,
    ] {
        assert!(matches!(take(&Fake { text: Some(value.into()), ..Default::default() }, 0), Taken::Skip(Why::Secret)));
    }
    for value in ["Order: 271828", "Reset your password: 30 days", "password = get_value()", r#"{"password":"optional"}"#,
        r#"{"password":"$ENV_VAR"}"#, r#"{"password":"https://example.org/reset"}"#, "maple orchard lantern"] {
        assert!(matches!(take(&Fake { text: Some(value.into()), ..Default::default() }, 0), Taken::Keep(_)));
    }
}

#[test]
fn labelled_passwords_are_skipped_without_losing_ordinary_copies() {
    let ordinary = [
        "forest lantern pocket", "silver-fern", "https://example.com/reset", "Passwords-Guide.md",
        "password: string;", "Password: optional", "Enter your password: use the one on file.",
    ];
    let private = [
        "Passphrase: \"forest lantern pocket\"", "Password: silver-fern", "Wi-Fi\nPassword: peach9",
    ];
    let copy = |text: &str| Fake { text: Some(text.into()), from: source(Some(FIREFOX), FIREFOX, "A page"), ..Default::default() };
    for text in private {
        assert!(matches!(take(&copy(text), 0), Taken::Skip(Why::Secret)), "an explicit password field was kept");
    }
    for text in ordinary {
        assert!(matches!(take(&Fake { html: true, ..copy(text) }, 0), Taken::Keep(_)), "page selection was filtered: {text}");
        // These were previously kept in plain Firefox text. They are indistinguishable from an
        // extension copy, so the user can now recover them with Keep it. A selection still passes.
        if matches!(text, "forest lantern pocket" | "silver-fern") {
            assert!(matches!(take(&copy(text), 0), Taken::Skip(Why::Firefox)));
        } else {
            assert!(matches!(take(&copy(text), 0), Taken::Keep(_)), "ordinary copy was filtered: {text}");
        }
    }
}

// The six synthetic strings missed in the original twelve-case review.
const BY_HAND: [&str; 6] = ["Summer2026!", "hunter2", "MyDog2019", "fluffybunny", "correct horse battery staple", "correct-horse-battery-staple"];

#[test]
fn firefox_plain_text() {
    let firefox = |text: &str| Fake { text: Some(text.into()), from: source(Some(FIREFOX), "other.exe", ""), ..Default::default() };
    let skip = |text: &str| matches!(take(&firefox(text), 0), Taken::Skip(_));
    for text in BY_HAND { assert!(skip(text)); }
    for text in ["one", "one two three", "one two three four five six seven eight nine ten"] { assert!(skip(text)); }
    for text in ["one two", "one two three.", "one two three four five six seven eight nine ten eleven",
        "https://example.com", "person@example.com", "src/file.rs", "one\ntwo", "cargo build --release"] { assert!(!skip(text)); }
    assert!(matches!(take(&Fake { html: true, ..firefox("one two three") }, 0), Taken::Keep(_)));
    let words: Vec<_> = include!("made/ordinary_copies.rs").into_iter().filter(|s| s.split_whitespace().count() == 1).collect();
    let lost = words.iter().filter(|s| skip(s)).count();
    let extra = words.iter().filter(|s| matches!(take(&firefox(s), 0), Taken::Skip(Why::Firefox))).count();
    let plain = words.iter().filter(|s| s.chars().all(char::is_alphabetic)).collect::<Vec<_>>();
    println!("ordinary alphabetic words dropped {}/{}", plain.iter().filter(|s| skip(s)).count(), plain.len());
    println!("ordinary single tokens dropped {lost}/{}, of which {extra} are Firefox guesses", words.len());
}

#[test]
fn history_needs_one_explicit_opt_in() {
    let folder = std::env::temp_dir().join(format!("rocker-consent-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    let file = folder.join("settings.txt");
    let enabled = || desk_clipboard::keep::Settings::enabled_in(&folder);
    assert!(!enabled());
    for (bytes, expected) in [
        (&b""[..], false), (b"keep=7\n", false), (b"on=0\n", false),
        (b"on=1\nkeep=7\n", true), (b"keep=30\r\non=1\r\n", true),
        (b"on=1\n\xff", false), (b"on=1\non=0\n", false), (b"on=0\non=1\n", false),
        (b"on=1\non=1\n", false), (b"on=invalid\non=1\n", false),
        (b"on=1\n on = 0\n", false), (b"on=01\n", false), (b"on=+1\n", false),
    ] {
        std::fs::write(&file, bytes).unwrap();
        assert_eq!(enabled(), expected, "synthetic settings {bytes:?}");
    }
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(folder).unwrap();
}

#[test]
fn privacy_signals_protect_even_ordinary_looking_text() {
    let mut kept = 0;
    for value in BY_HAND {
        let plain = || Fake { text: Some(value.into()), ..Default::default() };
        kept += usize::from(matches!(take(&plain(), 0), Taken::Keep(_)));
        let labelled = Fake { text: Some(format!("Password: \"{value}\"")), ..Default::default() };
        assert!(matches!(take(&labelled, 0), Taken::Skip(Why::Secret)));
        for mark in [(NEVER[0], None), (ZERO[0], Some(0)), (ZERO[0], None)] {
            let marked = Fake { marks: vec![mark], ..plain() };
            assert!(matches!(take(&marked, 0), Taken::Skip(Why::Private)));
            assert!(marked.read.borrow().is_empty());
        }
        let ignored = Fake { from: source(Some(r"C:\Apps\Notes.exe"), FIREFOX, ""), ..plain() };
        assert!(matches!(take_from(&ignored, 0, &programs("notes")), Taken::Skip(Why::Private)));
        assert_eq!(*ignored.read.borrow(), ["source"]);
    }
    println!("{kept} of {} unmarked copies kept", BY_HAND.len());
    assert!(kept <= 5);
}

#[test]
fn the_fixed_sets_and_what_each_loses() {
    let secret = desk_clipboard::shape::is_secret;
    let ordinary: &[&str] = &include!("made/ordinary_copies.rs");
    let lost = ordinary.iter().filter(|t| secret(t)).count();
    println!("{lost} of {} ordinary copies lost", ordinary.len());
    assert_eq!(ordinary.len(), 200);
    assert!(lost <= 1);

    let out = BY_HAND.iter().filter(|t| secret(t)).count();
    println!("{out} of {} synthetic passwords blocked by shape", BY_HAND.len());
    assert!(secret(BY_HAND[0]));

    let codes: Vec<String> = (0..1000u32).map(|n| format!("{:06}", (n * 997 + 123) % 1_000_000)).collect();
    let out = codes.iter().filter(|c| secret(c)).count();
    println!("{out} of {} six-digit codes stay out", codes.len());
    assert_eq!(out, codes.len());
}

/// Measure how often generated passwords are caught by their shape alone.
#[test]
fn how_many_made_up_passwords_the_shape_catches() {
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut pick = |from: &[u8]| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        from[(seed >> 20) as usize % from.len()] as char
    };
    let (small, big, digit, odd) = ("abcdefghijkmnopqrstuvwxyz", "ABCDEFGHJKLMNPQRSTUVWXYZ", "23456789", "!@#$%^&*");
    // Both make sure there's at least one of each kind that's asked for.
    for (name, kinds, len, least) in [
        ("letters and digits, 14 long", vec![small, big, digit], 14, 93.0),
        ("letters, digits, and marks, 14 long", vec![small, big, digit, odd], 14, 99.0),
        ("letters, digits, and marks, 20 long", vec![small, big, digit, odd], 20, 99.0),
        // Known to be weak, and said so in README.md.
        ("letters only, 20 long", vec![small, big], 20, 50.0),
        ("small letters and digits, 16 long", vec![small, digit], 16, 35.0),
    ] {
        let letters = kinds.concat();
        let mut make = || loop {
            let p: String = (0..len).map(|_| pick(letters.as_bytes())).collect();
            if kinds.iter().all(|k| p.contains(|c| k.contains(c))) {
                return p;
            }
        };
        let caught = (0..10_000).filter(|_| desk_clipboard::shape::is_secret(&make())).count();
        let share = caught as f32 / 100.0;
        println!("{name}: {share}% caught");
        assert!(share >= least, "{name}: only {share}%");
    }
}

#[test]
fn a_hundred_copies_in_a_second_and_a_fifty_megabyte_picture() {
    let k = Kept::new("many", win::now);
    k.keeper.change(|s| s.on = true);
    let now = win::now();
    let began = std::time::Instant::now();
    for i in 0..100 {
        k.copy(&Fake { text: Some(format!("copy {i}")), ..Default::default() }, now);
    }
    k.keeper.finish();
    println!("100 copies saved in {:?}", began.elapsed());
    assert!(began.elapsed().as_millis() < 1000);
    assert_eq!(k.texts(), (0..100).map(|i| format!("copy {i}")).collect::<Vec<_>>());

    // 4096 by 3200 is 50 MB.
    let dots = (0..4096u32 * 3200).flat_map(|i| [(i / 4096) as u8, (i % 4096 / 16) as u8, (i * 7 % 251) as u8, 255]).collect();
    let p = picture::Picture { wide: 4096, tall: 3200, dots };
    let dib = picture::to_dib(&p);
    assert!(dib.len() > 50_000_000);
    let began = std::time::Instant::now();
    k.copy(&Fake { dib: Some(dib), ..Default::default() }, now);
    k.keeper.finish();
    println!("a 50 MB picture saved in {:?}", began.elapsed());
    let all = k.keeper.read().unwrap();
    let (id, _, head) = all.last().unwrap();
    assert_eq!((head.kind, head.size), (Kind::Picture, [4096, 3200]));
    let back = k.keeper.with(|s| Ok(s.part(*id, Part::Picture))).unwrap().unwrap();
    assert!(picture::from_png(&back).unwrap().dots == p.dots, "it isn't the same picture");
    let small = k.keeper.with(|s| Ok(s.part(*id, Part::Small))).unwrap().unwrap();
    assert_eq!(picture::size_of_png(&small), Some((960, 750)));
}

static LATER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[test]
fn it_goes_when_its_time_is_up_and_settings_last() {
    fn clock() -> u64 {
        win::now() + LATER.load(std::sync::atomic::Ordering::Relaxed)
    }
    let k = Kept::new("time", clock);
    assert!(!k.keeper.settings().on, "history starts disabled");
    assert_eq!(k.keeper.settings().keep, 7);
    k.keeper.change(|s| s.on = true);
    for t in ["one", "two"] {
        k.copy(&Fake { text: Some(t.into()), ..Default::default() }, clock());
    }
    k.keeper.skipped(Why::Private);
    assert_eq!(k.texts().len(), 2);
    let id = k.keeper.read().unwrap()[0].0;
    k.keeper.with(|s| s.pin(id, true, clock())).unwrap();
    assert_eq!(k.keeper.said().skipped, 1);
    LATER.store(7 * DAY - 60, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(k.texts().len(), 2);
    assert_eq!(k.keeper.said().skipped, 0, "that was another day");
    LATER.store(7 * DAY + 60, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(k.texts(), ["one"], "the pinned one stays");
    k.keeper.stop();
    let again = Keeper::start(&k.folder, clock, k.log.clone());
    assert!(again.settings().on);
    again.finish();
    assert_eq!(again.read().unwrap().len(), 1);
    // A shorter time works at once.
    again.copied(Copied { what: What::Text { text: "old".into(), rich: [None, None] }, from: None, when: clock() - 2 * DAY });
    again.finish();
    assert_eq!(again.read().unwrap().len(), 2);
    again.keep_for(1);
    assert_eq!(again.with(|s| Ok(s.len())).unwrap(), 1);
    again.stop();
    // A settings file nobody can read turns it off, and nothing goes early.
    std::fs::write(k.folder.join("settings.txt"), [0xFF, 0, 0xFE]).unwrap();
    let again = Keeper::start(&k.folder, clock, k.log.clone());
    assert_eq!((again.settings().on, again.settings().keep), (false, 30));
    again.stop();
}

#[test]
fn nothing_here_can_reach_the_network() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR"));
    let banned = ["Win32_Networking", "Win32_NetworkManagement", "std::net", "TcpStream", "UdpSocket", "WinHttp", "InternetOpen", "reqwest", "hyper"];
    let mut files = vec![src.join("Cargo.toml")];
    files.extend(std::fs::read_dir(src.join("src")).unwrap().flatten().map(|f| f.path()).filter(|p| p.is_file()));
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        for b in banned {
            assert!(!text.contains(b), "{} has {b}", f.display());
        }
    }
}
