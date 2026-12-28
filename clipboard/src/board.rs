//! What to keep from a copy. Check for copies restored by the history, privacy marks, and ignored or private sources
//! before inspecting the contents.
//!
//! [`Board`] is all this program sees of a clipboard. The real one is in `win.rs`, and the tests have a made-up one.

use std::cell::OnceCell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use crate::shape;

/// Placed on what we put back, so it isn't kept a second time.
pub const OURS: &str = "Desk Control clipboard history";

/// Any data under these names means nobody should record the copy. The first is Microsoft's:
/// https://learn.microsoft.com/windows/win32/dataxchg/clipboard-formats#cloud-clipboard-and-clipboard-history-formats
/// The second is what password managers agreed on before that, and Ditto and KeePass use it.
pub const NEVER: [&str; 2] = ["ExcludeClipboardContentFromMonitorProcessing", "Clipboard Viewer Ignore"];

/// These hold a number, and 0 means no. The first is Windows' own history. The second only asks that a copy stays
/// off other PCs, but whoever sets it is being careful, so it's skipped too.
pub const ZERO: [&str; 2] = ["CanIncludeInClipboardHistory", "CanUploadToCloudClipboard"];

/// Chrome, Edge, and the others built on Chromium put the page a copy came from here. For an extension that's its own name.
pub const PAGE: &str = "Chromium internal source URL";

/// Password managers, by executable name.
const MANAGERS: &[&str] = &["protonpass.exe", "bitwarden.exe", "keepass.exe", "keepassxc.exe", "1password.exe", "nordpass.exe", "enpass.exe"];

/// Their extensions. Proton Pass from proton.me/support/deploy-browser-extension, for Chrome and Edge. Bitwarden from
/// its own source, native-messaging.main.ts, for Chrome, the Chrome beta, Edge, and Opera.
/// 1Password Chrome and Edge IDs: https://support.1password.com/deploy-1password-browser/
const EXTENSIONS: &[&str] = &[
    "ghmbeldphafepmbegfdlkpapadhbakde",
    "gcllgfdnfnllodcaambdaknbipemelie",
    "nngceckbapebfimnlniiiahkandclblb",
    "hccnnhgbibccigepcmlgppchkpfdophk",
    "jbkfoedolllekgbhcbcoahefnbanhhlh",
    "ccnckbpmaceehanjmeomladnmlffdjgn",
    "aeblfdkhhhdcdjpifhhbdiojplfjncoa",
    "dppgmdbiimibapkepcbdbmkaabgiofem",
];

/// More than this in one copy isn't kept. It's four pictures of a 4K screen.
pub const MOST: usize = 256 << 20;

/// Who made a copy, as far as Windows can say.
#[derive(Clone, Debug, Default)]
pub struct Source {
    /// The program that owns the clipboard, when there is one.
    pub owner: Option<PathBuf>,
    /// The program whose window was in front, and that window's title.
    pub front: Option<PathBuf>,
    pub title: String,
}

/// A picture as it was copied.
#[derive(Debug)]
pub enum Raw {
    Png(Vec<u8>),
    /// Windows' own kind, without a file header.
    Dib(Vec<u8>),
}

pub trait Board {
    /// Whether there's something under this name. Never reads it.
    fn has(&self, name: &str) -> bool;
    /// The number under this name. Nothing when it can't be read.
    fn number(&self, name: &str) -> Option<u32>;
    fn source(&self) -> Source;
    /// The page it was copied from, when a browser says.
    fn page(&self) -> Option<String>;

    // Only asked once everything above has been.
    fn files(&self) -> Option<Vec<PathBuf>>;
    fn text(&self) -> Option<String>;
    fn picture(&self) -> Option<Raw>;
    /// The same text with its fonts and links, for programs that want it: "HTML Format" and "Rich Text Format".
    fn rich(&self) -> [Option<Vec<u8>>; 2];
}

#[derive(Debug)]
pub enum What {
    Text { text: String, rich: [Option<Vec<u8>>; 2] },
    Files(Vec<PathBuf>),
    Picture(Raw),
}

/// A copy to keep.
#[derive(Debug)]
pub struct Copied {
    pub what: What,
    /// The program it came from.
    pub from: Option<PathBuf>,
    /// Seconds since 1970.
    pub when: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// It was marked, or it came from a password manager or a private window.
    Private,
    /// It looks like a key or a password.
    Secret,
    /// Unmarked Firefox plain text. Only this decision can be reconsidered.
    Firefox,
    TooBig,
}

#[derive(Debug)]
pub enum Taken {
    Keep(Copied),
    Skip(Why),
    /// Our own, or nothing we know how to keep.
    Nothing,
}

pub fn take(board: &dyn Board, when: u64) -> Taken {
    take_from(board, when, &[])
}

/// The same, with a configured list of programs whose copies are always skipped, as [`programs`] gives it.
pub fn take_from(board: &dyn Board, when: u64, ignore: &[String]) -> Taken {
    take_checked(board, when, ignore, &OnceCell::new(), &|| true)
}

/// Windows can ask the owner to render a format on demand. Check again between reads.
pub(crate) fn take_checked(board: &dyn Board, when: u64, ignore: &[String], apps: &OnceCell<Apps>, allowed: &dyn Fn() -> bool) -> Taken {
    read_copy(board, when, ignore, apps, allowed, false)
}

pub(crate) fn read_copy(board: &dyn Board, when: u64, ignore: &[String], apps: &OnceCell<Apps>, allowed: &dyn Fn() -> bool, keep_firefox: bool) -> Taken {
    if board.has(OURS) {
        return Taken::Nothing;
    }
    if marked(board) {
        return Taken::Skip(Why::Private);
    }
    let source = board.source();
    let apps = apps.get_or_init(|| Apps::new(source.owner.as_deref(), source.front.as_deref()));
    if apps.private(ignore) || (apps.front == "firefox.exe" && source.title.ends_with("Private Browsing"))
        || !allowed() || board.page().is_some_and(|p| from_manager(&p)) || !allowed()
    {
        return Taken::Skip(Why::Private);
    }
    let from = source.owner.or(source.front);
    let what = if let Some(files) = board.files().filter(|f| !f.is_empty()) {
        What::Files(files)
    } else if !allowed() {
        return Taken::Skip(Why::Private);
    } else if let Some(text) = board.text().filter(|t| !t.trim().is_empty()) {
        if text.len() > MOST {
            return Taken::Skip(Why::TooBig);
        }
        if shape::is_secret(&text) {
            return Taken::Skip(Why::Secret);
        }
        if !allowed() {
            return Taken::Skip(Why::Private);
        }
        let rich = board.rich();
        if !keep_firefox && (apps.owner == "firefox.exe" || apps.front == "firefox.exe")
            && !rich[0].as_ref().is_some_and(|html| html.split(|&b| b == b'<').skip(1).any(|s| s.first().is_some_and(u8::is_ascii_alphabetic) && s.contains(&b'>')))
            && firefox_plain(&text) {
            return Taken::Skip(Why::Firefox);
        }
        What::Text { text, rich }
    } else if !allowed() {
        return Taken::Skip(Why::Private);
    } else if let Some(raw) = board.picture() {
        let (Raw::Png(bytes) | Raw::Dib(bytes)) = &raw;
        if bytes.len() > MOST {
            return Taken::Skip(Why::TooBig);
        }
        What::Picture(raw)
    } else {
        return Taken::Nothing;
    };
    if allowed() { Taken::Keep(Copied { what, from, when }) } else { Taken::Skip(Why::Private) }
}

// Firefox gives an extension's writeText the same format as a plain copy from a page.
// Prefer a reversible skip for short words and passphrases. The ordinary secret checks run first.
fn firefox_plain(text: &str) -> bool {
    if text.contains(['\r', '\n']) || text.chars().take(129).count() > 128 { return false }
    let s = text.trim();
    let words = s.split_whitespace().count();
    if words != 1 {
        return (3..=10).contains(&words) && s.chars().all(|c| c.is_alphanumeric() || c.is_whitespace());
    }
    if s.contains("://") || ["www.", "mailto:", "tel:", "./", "../", "~/"].iter().any(|p| s.starts_with(*p))
        || s.starts_with(['/', '\\', '=']) || s.contains('\\')
        || s.contains('/') && (s.contains('.') || s.contains(':'))
        || s.rsplit_once('.').is_some_and(|(base, ext)| !base.is_empty() && (2..=5).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphabetic()))
        || s.split_once('@').is_some_and(|(name, site)| !name.is_empty() && site.contains('.') && !site.ends_with('.'))
        || s.ends_with(['.', ',', ';', ':', '?']) || s.starts_with("--") || s.contains(['|', '>', '<', '(', ')', '=']) {
        return false;
    }
    true
}

/// A mark that's there but can't be read counts as no.
fn marked(board: &dyn Board) -> bool {
    NEVER.iter().any(|n| board.has(n)) || ZERO.iter().any(|n| board.has(n) && board.number(n).unwrap_or(0) == 0)
}

/// Keep only executable names while a copy is pending. Neither titles nor URLs enter the queue.
#[derive(Default)]
pub(crate) struct Apps {
    owner: String,
    front: String,
}

impl Apps {
    pub(crate) fn new(owner: Option<&Path>, front: Option<&Path>) -> Self {
        Self { owner: owner.map(program).unwrap_or_default(), front: front.map(program).unwrap_or_default() }
    }

    pub(crate) fn private(&self, ignore: &[String]) -> bool {
        let named = |n: &str| MANAGERS.contains(&n) || ignore.iter().any(|i| i == n || (!i.ends_with(".exe") && n.strip_suffix(".exe") == Some(i.as_str())));
        named(&self.owner) || named(&self.front)
    }
}

fn from_manager(page: &str) -> bool {
    page.split_once("://").is_some_and(|(kind, rest)| kind.ends_with("-extension") && EXTENSIONS.iter().any(|e| rest.starts_with(e)))
}

/// "firefox.exe"
pub fn program(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().to_lowercase()
}

/// Parse the configured list of programs to ignore: "Notes; C:\Tools\Vault.exe, signal" is notes.exe, vault.exe,
/// and signal.exe.
pub fn programs(list: &str) -> Vec<String> {
    let one = |p: &str| {
        let name = program(Path::new(p.trim().trim_matches(['"', '\''])));
        if name.is_empty() || name.contains('.') { name } else { name + ".exe" }
    };
    list.split([';', ',']).map(one).filter(|p| !p.is_empty()).collect()
}

impl Copied {
    /// The same for the same thing copied twice.
    pub fn mark(&self) -> u64 {
        let mut h = DefaultHasher::new();
        match &self.what {
            What::Text { text, .. } => (1, text).hash(&mut h),
            What::Files(files) => (2, files).hash(&mut h),
            What::Picture(Raw::Png(b)) => (3, b).hash(&mut h),
            What::Picture(Raw::Dib(b)) => (4, b).hash(&mut h),
        }
        h.finish()
    }

    /// About how much memory it takes.
    pub fn size(&self) -> usize {
        match &self.what {
            What::Text { text, rich } => text.len() + rich.iter().flatten().map(Vec::len).sum::<usize>(),
            What::Files(files) => files.iter().map(|f| f.as_os_str().len()).sum(),
            What::Picture(Raw::Png(b) | Raw::Dib(b)) => b.len(),
        }
    }
}
