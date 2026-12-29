//! Turns what he typed into one list, best guess first.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use rocker_theme::Basic;

use crate::act::Deed;
use crate::apps::App;
use crate::names::Names;
use crate::pages::PAGES;
use crate::score::{self, Care, Query};
use crate::sums;
use crate::t3::Project;
use crate::used::Used;
use crate::{Thing, icons};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    App,
    File,
    Folder,
    Page,
    /// His own: looks, lights, This PC.
    Own,
    T3,
    Sum,
    Web,
    Direct,
    Window,
}

#[derive(Clone, Debug)]
pub enum Icon {
    /// One of Lucide's, and its colour when that means something.
    Shape(&'static str, Option<[u8; 3]>),
    App(String),
    Basic(Basic),
    FileType(String, Basic),
}

impl Icon {
    pub fn cache_key(&self) -> Option<&str> {
        match self { Self::App(key) | Self::FileType(key, _) => Some(key), _ => None }
    }
}

/// One row.
#[derive(Clone, Debug)]
pub struct Found {
    pub kind: Kind,
    pub name: String,
    /// What it is, or where: "App", "Settings", or the last two folders.
    pub near: String,
    pub verb: String,
    pub icon: Icon,
    pub does: Does,
    /// What it's remembered by. Empty for what isn't worth remembering.
    pub key: String,
    /// The whole folder, for a file.
    pub place: String,
    pub when: u32,
    /// It has a list of what's using memory beside it.
    pub memory: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Does {
    Deed(Deed),
    /// The app has this window open, and can be started if it's gone by then.
    Switch(isize, String),
    /// One of Desk Control's own, by its id.
    Thing(String),
    Power(crate::start::Power),
    Forget,
}

impl Found {
    pub fn path(&self) -> Option<&Path> {
        match &self.does {
            Does::Deed(Deed::File(p)) => Some(p),
            _ => None,
        }
    }

    /// Only things worth looking at get something beside the list.
    pub fn seen(&self) -> bool {
        // Don't open or preview a path (possibly on a network drive) as he types.
        self.memory || (self.kind != Kind::Direct && self.path().is_some())
    }
}

/// Everything there is to find, apart from the names.
#[derive(Default)]
pub struct Items {
    pub apps: Vec<App>,
    /// The front window of each app that's open.
    pub open: HashMap<String, isize>,
    pub open_counts: HashMap<String, u32>,
    pub titles: Vec<(isize, String)>,
    pub things: Vec<Thing>,
    pub projects: Vec<Project>,
    /// Where T3 Code itself is, for a project with no chat.
    pub t3: Option<String>,
    pub browser: &'static str,
}

pub struct Results {
    pub rows: Vec<Found>,
    /// How many there are in all, which can be more than `rows` holds.
    pub count: usize,
}

/// As far as the arrows go. Nobody arrows past this, and each row costs a little.
const MOST: usize = 300;
/// What "Forget what I've opened" answers to.
const FORGET: &str = "Clear search history";

pub fn find(typed: &str, names: &Names, items: &Items, used: &Used, home: &Path, now: u64) -> Results {
    let target = direct(typed.trim(), items);
    let Some(q) = Query::new(typed) else { return lately(names, items, used, home, now) };
    // A pick only moves up if it still matches. Hash the query once per keystroke.
    let preferred = used.preferred(typed);
    let boost = |key: &str| used.boost(key, now) + if Some(key) == preferred { 100.0 } else { 0.0 };
    let power = crate::start::Power::matching(typed);
    let settings_home = typed.trim().eq_ignore_ascii_case("settings");
    let mut scored: Vec<(f32, Found)> = Vec::new();
    let mut add = |fit: f32, more: f32, found: Found| {
        if fit > 0.0 {
            // A past visit to a page mustn't put it ahead of "restart" or the Settings homes.
            let setting = found.kind == Kind::Page && (matches!(power, Some((_, true))) || (settings_home && fit < score::EXACT));
            let history = if setting { 0.0 } else { boost(&found.key) };
            scored.push((fit + more + history, found));
        }
    };
    let mut settings_app = false;
    for a in &items.apps {
        let open = if items.open.contains_key(&a.id) { 2.0 } else { 0.0 };
        // Installers leave these in the Start menu, often without saying what they'd remove. Never the best guess.
        let remover = if a.name.starts_with("Uninstall") { -40.0 } else { 0.0 };
        // File Explorer also opens every shortcut that's only a folder.
        let program = Path::new(&a.exe).file_stem().is_some_and(|p| p.eq_ignore_ascii_case(typed.trim()) && !p.eq_ignore_ascii_case("explorer"));
        let fit = q.fit(&a.name, "", Care::Typos);
        let fit = match program {
            // cmd and regedit. Under a name that says it, because a lot of shortcuts run powershell or control.
            true if fit < score::WORD => score::RUNS,
            // Code is what Visual Studio Code calls itself.
            true if !a.name.to_lowercase().starts_with(&typed.trim().to_lowercase()) => fit + 6.0,
            _ => fit,
        };
        if fit == 0.0 { continue; }
        // Windows' own tools are in the list whether or not anybody ever opens them, unless he typed the very one. The
        // rest he chose to have.
        let tool = if comes_with_windows(&a.exe) && !program { -6.0 } else { 0.0 };
        settings_app |= windows_settings(a);
        add(fit, 10.0 + open + tool + remover, app(a, items));
    }
    if let Some((action, exact)) = power {
        let icon = Icon::Shape(icons::shape("power"), None);
        let row = plain(Kind::Own, action.name(), "Power", "Choose", icon, Does::Power(action), String::new());
        // An exact app name still beats a partial power command.
        add(if exact { score::EXACT } else { score::RUNS }, 8.0, row);
    }
    for (window, title) in &items.titles {
        let fit = q.fit(title, "", Care::Short);
        if fit > 0.0 {
            let action = Does::Deed(Deed::SwitchTo(*window));
            let icon = Icon::Shape(icons::shape("monitor"), None);
            add(fit, 3.0, plain(Kind::Window, title, "Window", "Switch to", icon, action, String::new()));
        }
    }
    if !items.apps.iter().any(|app| app.name.eq_ignore_ascii_case("Recycle Bin")) {
        add(q.fit("Recycle Bin", "trash deleted files", Care::Typos), 6.0, crate::start::recycle_bin());
    }
    for (i, p) in PAGES.iter().enumerate() {
        // Keep the Start menu's Switch to action when it already found Windows Settings.
        if p.link.is_empty() && settings_app { continue; }
        let fit = q.fit(p.name, &format!("{} settings", p.words), Care::Typos);
        if fit > 0.0 { add(fit, 5.0, page(i)); }
    }
    for t in &items.things {
        add(q.fit(&t.name, &t.words.to_lowercase(), Care::Typos), 8.0, thing(t));
    }
    for p in &items.projects {
        add(q.fit(&p.name, "t3 project", Care::Typos), 4.0, project(p, items));
    }
    // It can't be undone, so it's never the best guess for a stray word.
    add(q.fit(FORGET, "forget what I've opened", Care::Strict), -30.0, forget());

    // The drive and folders above an indexed root aren't searchable words.
    // Match the final component without asking the disk or a network share.
    let leaf = target.as_ref().and_then(|row| match row.path() {
        Some(path) => path.file_name()?.to_str(),
        None => row.name.split_once("://").map(|(_, rest)| rest),
    }).and_then(Query::new);
    let (files, count) = files(leaf.as_ref().unwrap_or(&q), names, used, now, scored.len(), boost);
    let count = count + scored.len();
    let mut all: Vec<(f32, Result<Found, u32>)> = scored.into_iter().map(|(s, f)| (s, Ok(f))).collect();
    all.extend(files.into_iter().map(|(s, id)| (s, Err(id))));
    // The rest stay in the order they were listed in, which has the page he's likelier to mean first.
    let tie = |f: &Result<Found, u32>| match f {
        Ok(f) => (f.name.len(), ""),
        Err(id) => (names.name(*id).len(), names.name(*id)),
    };
    all.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| tie(&a.1).cmp(&tie(&b.1))));
    let best = all.first().map_or(0.0, |a| a.0);
    all.truncate(MOST);
    let mut rows: Vec<Found> = all.into_iter().map(|(_, f)| f.unwrap_or_else(|id| file(names, id, home))).collect();
    let mut count = count;
    if let Some(s) = sums::work_out(typed)
        && !(looks_like_a_date(typed.trim()) && !rows.is_empty())
    {
        // A name that's exactly what he typed comes before a sum.
        rows.insert(if best > 90.0 { 1 } else { 0 }, sum(s));
        count += 1;
    }
    if let Some(row) = target {
        add_direct(&mut rows, row);
        count += 1;
    }
    Results { rows, count }
}

/// A bare domain can be a file name. Explicit addresses and paths always open first.
fn add_direct(rows: &mut Vec<Found>, target: Found) {
    let name = &target.name;
    let explicit = target.path().is_some() || name.contains("://") || www(name);
    let at = if !explicit && let Some(i) = rows.iter().position(|r| r.kind == Kind::File && r.name.eq_ignore_ascii_case(name)) {
        rows[..=i].rotate_right(1);
        1
    } else {
        0
    };
    rows.insert(at, target);
    rows.truncate(MOST);
}

fn www(text: &str) -> bool {
    text.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("www."))
}

/// 2026-12 or 2026-12-26, which are also subtractions.
fn looks_like_a_date(typed: &str) -> bool {
    let parts: Vec<&str> = typed.split('-').collect();
    let digits = |p: &str, n: usize| p.len() == n && p.bytes().all(|b| b.is_ascii_digit());
    (2..=3).contains(&parts.len()) && digits(parts[0], 4) && parts[1..].iter().all(|p| digits(p, 2))
}

/// The best files and folders, with their scores, and how many fit.
fn files(q: &Query, names: &Names, used: &Used, now: u64, others: usize, boost: impl Fn(&str) -> f32) -> (Vec<(f32, u32)>, usize) {
    // There are a few hundred apps and settings, and half a million names have something for nearly any word.
    let less = if q.dotted { 0.0 } else { 16.0 };
    let mut found = look(q, names, now, Care::Short);
    // Only when there's next to nothing, and none of it fits well, is it worth wondering whether he mistyped.
    // A folder he's only typed part of so far says as little about that as one he's typed all of.
    let good = |f: &(f32, u32)| f.0 >= score::WORD || alone(q, names, f.1, now, &NEAR) >= score::WORD;
    if found.1 + others < 4 && !found.0.iter().any(good) && q.could_be_mistyped() {
        found = look(q, names, now, Care::Typos);
    }
    let (mut best, count) = found;
    let mut have: HashSet<u32> = best.iter().map(|b| b.1).collect();
    let history = used.has_files();
    for (s, id) in &mut best {
        *s -= less;
        if history {
            *s += boost(&key(&names.path(*id)));
        }
    }
    // What he's opened before may be too far down to have been kept.
    for path in used.files() {
        if let Some(id) = names.find(Path::new(path)).filter(|id| !have.contains(id)) {
            let s = alone(q, names, id, now, &PARTLY);
            if s > 0.0 {
                have.insert(id);
                best.push((s - less + boost(&format!("file:{path}")), id));
            }
        }
    }
    (best, count)
}

#[derive(PartialEq)]
struct Kept(f32, u32);

impl Eq for Kept {}

impl PartialOrd for Kept {
    fn partial_cmp(&self, other: &Kept) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// The lowest score is on top of the heap, ready to be dropped.
impl Ord for Kept {
    fn cmp(&self, other: &Kept) -> Ordering {
        other.0.total_cmp(&self.0).then(self.1.cmp(&other.1))
    }
}

/// What a word that's the file's own folder counts for. A folder has to fit better than this to count at all.
const ABOVE: f32 = 40.0;
/// By how near the folder is: none, further up, the one above the file's own, and its own. A date can add 3 to a file, so
/// one step has to be worth more than that among a few words. The rest go down, and its own doesn't go up, or a folder
/// would beat a name that has every word in it.
const NEAR: [f32; 4] = [0.0, 30.0, 32.0, ABOVE];
/// The same for a folder he hasn't typed all of, such as Harborview for harbor. Its steps are as big, and its own is one step
/// under the one above in [`NEAR`], so a file in Harbor\May comes before it.
const PARTLY: [f32; 4] = [0.0, 14.0, 16.0, 24.0];

/// The same folders, seen from one further down. Each word has two bits, an index into [`NEAR`], and two more in the upper half,
/// one into [`PARTLY`].
fn further(up: u32) -> u32 {
    let (low, high) = (up & 0x5555_5555, up >> 1 & 0x5555_5555);
    (low & high) << 1 | (low ^ high)
}

fn near(up: u32, word: usize) -> f32 {
    NEAR[(up >> (2 * word) & 3) as usize].max(PARTLY[(up >> (16 + 2 * word) & 3) as usize])
}

/// The most `bonus` can add.
const BONUS: f32 = 5.0;

/// Check every name, on a few threads.
fn look(q: &Query, names: &Names, now: u64, care: Care) -> (Vec<(f32, u32)>, usize) {
    let end = names.end();
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get() / 3).clamp(1, 6) as u32;
    let threads = if end < 20_000 { 1 } else { threads };
    let each = end.div_ceil(threads).max(1);
    let parts: Vec<(u32, u32)> = (0..threads).map(|t| (t * each, ((t + 1) * each).min(end))).filter(|(a, b)| a < b).collect();
    if let [w] = &q.words[..] {
        let part = |(from, to): (u32, u32)| {
            let mut keep = Keep::default();
            for id in from..to {
                if w.could_fit(names.letters(id), care)
                    && let Some(n) = names.get(id)
                {
                    keep.offer(q.for_file(score::word(n.text, n.wide, w, care)), id, names, now);
                }
            }
            keep
        };
        return Keep::together(split(&parts, &part));
    }
    // With several words, some can be in the name and the rest in the folders above it. So first which words each folder
    // answers, and how near, down from the top, since a folder always comes before what's in it.
    let words = &q.words[..q.words.len().min(8)];
    let every = ((1u16 << words.len()) - 1) as u8;
    let mut above = vec![0u32; end as usize];
    std::thread::scope(|s| {
        for (t, chunk) in above.chunks_mut(each as usize).enumerate() {
            s.spawn(move || {
                for (id, bits) in (t as u32 * each..).zip(chunk).filter(|(id, _)| names.is_dir(*id)) {
                    for (i, w) in words.iter().enumerate().filter(|(_, w)| w.could_fit(names.letters(id), care)) {
                        if names.get(id).is_some_and(|n| score::word(n.text, n.wide, w, care) > ABOVE) {
                            *bits |= 3 << (2 * i);
                        }
                    }
                    if *bits != 0 && names.get(id).is_some_and(|n| !score::all_typed(n.text, n.wide, words)) {
                        *bits <<= 16;
                    }
                }
            });
        }
    });
    for id in 0..end {
        if let Some(p) = names.parent(id).filter(|_| names.is_dir(id)) {
            above[id as usize] |= further(above[p as usize]);
        }
    }
    // Then the names. One has to hold every word its folders don't, which rules out nearly all of them unread.
    let part = |(from, to): (u32, u32)| {
        let mut keep = Keep::default();
        for id in from..to {
            let up = names.parent(id).map_or(0, |p| above[p as usize]);
            let letters = names.letters(id);
            if words.iter().enumerate().any(|(i, w)| near(up, i) == 0.0 && !w.could_fit(letters, care)) {
                continue;
            }
            let Some(n) = names.get(id) else { continue };
            let (mut sum, mut own) = (0.0, 0u8);
            for (i, w) in words.iter().enumerate() {
                let mut s = if w.could_fit(letters, care) { score::word(n.text, n.wide, w, care) } else { 0.0 };
                if s > 0.0 {
                    own |= 1 << i;
                } else {
                    s = near(up, i);
                    if s == 0.0 {
                        own = 0;
                        break;
                    }
                }
                sum += s;
            }
            if own != 0 {
                let whole = if own == every { q.whole_fit(n.text, n.wide) } else { 0.0 };
                keep.offer(q.for_file((sum / words.len() as f32).max(whole)), id, names, now);
            }
        }
        keep
    };
    Keep::together(split(&parts, &part))
}

fn split<T: Send>(parts: &[(u32, u32)], job: &(impl Fn((u32, u32)) -> T + Sync)) -> Vec<T> {
    let Some((&first, rest)) = parts.split_first() else { return Vec::new() };
    std::thread::scope(|s| {
        let rest: Vec<_> = rest.iter().map(|&p| s.spawn(move || job(p))).collect();
        let mut out = vec![job(first)];
        out.extend(rest.into_iter().filter_map(|t| t.join().ok()));
        out
    })
}

#[derive(Default)]
struct Keep {
    best: BinaryHeap<Kept>,
    count: usize,
}

impl Keep {
    fn offer(&mut self, s: f32, id: u32, names: &Names, now: u64) {
        if s <= 0.0 {
            return;
        }
        let full = self.best.len() >= MOST;
        // Working out where it is takes longer than anything else here, so not for one that can't make it.
        if full && self.best.peek().is_some_and(|k| s + BONUS <= k.0) {
            self.count += (names.all_here() || names.is_here(names.root_of(id))) as usize;
            return;
        }
        let Some(more) = bonus(names, id, now) else { return };
        self.count += 1;
        self.best.push(Kept(s + more, id));
        if full {
            self.best.pop();
        }
    }

    fn together(all: Vec<Keep>) -> (Vec<(f32, u32)>, usize) {
        let count = all.iter().map(|k| k.count).sum();
        let mut best: Vec<(f32, u32)> = all.into_iter().flat_map(|k| k.best).map(|k| (k.0, k.1)).collect();
        best.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        best.truncate(MOST);
        (best, count)
    }
}

fn comes_with_windows(exe: &str) -> bool {
    static WINDOWS: OnceLock<String> = OnceLock::new();
    let folder = WINDOWS.get_or_init(|| std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()).to_lowercase() + "\\");
    exe.to_lowercase().starts_with(folder.as_str())
}

/// New things, folders, and things near the top are likelier. None when it's somewhere that can't be reached now.
fn bonus(names: &Names, id: u32, now: u64) -> Option<f32> {
    let days = now.saturating_sub(names.when(id) as u64) as f32 / 86400.0;
    let mut more = (3.0 - days).clamp(0.0, 3.0) + if names.is_dir(id) { 2.0 } else { 0.0 };
    let name = names.name(id);
    if name.starts_with('.') || name.starts_with("~$") {
        more -= 6.0;
    }
    let (mut at, mut deep) = (id, 0);
    let mut hidden = false;
    while let Some(p) = names.get(at).and_then(|n| n.parent) {
        (at, deep) = (p, deep + 1);
        // Folders like .claude and .cache are programs' own.
        hidden |= names.name(p).starts_with('.');
    }
    if !names.is_here(at as usize) {
        return None;
    }
    // Being new or a folder says nothing about programs' own files.
    if deep > 5 {
        more = more.min(0.0);
    }
    if hidden {
        more -= 8.0;
    }
    // Prefer current files when the build profile names an archive root.
    let archive = env!("ROCKER_ARCHIVE_ROOT");
    if !archive.is_empty() && names.name(at) == archive {
        more -= 4.0;
    }
    // What people name and look for is near the top. Further down it's mostly programs' own files, which are named after
    // every word there is.
    Some(more - deep as f32 * 0.4 - (deep - 5).clamp(0, 8) as f32 * 3.0)
}

/// The score one file gets in [`look`], without looking at the rest. `partly` is what a folder he hasn't typed all of counts for.
fn alone(q: &Query, names: &Names, id: u32, now: u64, partly: &[f32; 4]) -> f32 {
    let Some(n) = names.get(id) else { return 0.0 };
    let mut sum = 0.0;
    let mut own = 0;
    let words = &q.words[..q.words.len().min(8)];
    for w in words {
        let s = score::word(n.text, n.wide, w, Care::Short);
        own += (s > 0.0) as usize;
        sum += if s > 0.0 {
            s
        } else {
            let (mut at, mut far, mut best) = (n.parent, NEAR.len() - 1, 0.0f32);
            while let Some(f) = at.and_then(|p| names.get(p)) {
                if score::word(f.text, f.wide, w, Care::Short) > ABOVE {
                    best = best.max(if score::all_typed(f.text, f.wide, words) { NEAR[far] } else { partly[far] });
                }
                (at, far) = (f.parent, (far - 1).max(1));
            }
            if best == 0.0 { return 0.0; }
            best
        };
    }
    if own == 0 { return 0.0; }
    let whole = if own == words.len() { q.whole_fit(n.text, n.wide) } else { 0.0 };
    bonus(names, id, now).map_or(0.0, |b| q.for_file((sum / words.len() as f32).max(whole)) + b)
}

pub(crate) fn key(path: &Path) -> String {
    format!("file:{}", path.display())
}

/// A folder the way he'd say it, from his own folder down.
pub(crate) fn said(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(p) if p.as_os_str().is_empty() => "Your user folder".into(),
        Ok(p) => p.display().to_string(),
        Err(_) => path.display().to_string(),
    }
}

fn file(names: &Names, id: u32, home: &Path) -> Found {
    let path = names.path(id);
    let place = path.parent().map(|p| said(p, home)).unwrap_or_default();
    // The last two folders tell files with the same name apart. The rest is beside the list.
    let parts: Vec<&str> = place.split('\\').collect();
    let near = parts[parts.len().saturating_sub(2)..].join("\\");
    let dir = names.is_dir(id);
    let name = names.name(id).to_owned();
    let icon = if dir { Icon::Basic(Basic::Explorer) } else { file_icon(&name) };
    Found {
        kind: if dir { Kind::Folder } else { Kind::File },
        near,
        verb: "Open".into(),
        icon,
        key: key(&path),
        does: Does::Deed(Deed::File(path)),
        place,
        when: names.when(id),
        name,
        memory: false,
    }
}

fn file_icon(name: &str) -> Icon {
    match icon_for(name) {
        "image" => Icon::Basic(Basic::Picture),
        "code" => Icon::Basic(Basic::Code),
        "file-text" => {
            let extension = name.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase()).unwrap_or_default();
            if extension.len() <= 16 && !extension.is_empty() && extension.bytes().all(|b| b.is_ascii_alphanumeric()) {
                Icon::FileType(format!("type:.{extension}"), Basic::File)
            } else {
                Icon::Basic(Basic::File)
            }
        }
        _ => Icon::Basic(Basic::File),
    }
}

pub(crate) fn icon_for(name: &str) -> &'static str {
    const CODE: [&str; 26] = [
        "rs", "js", "mjs", "ts", "tsx", "jsx", "json", "py", "pyw", "ps1", "sh", "bat", "cmd", "css", "c", "h", "cpp", "cs", "go", "java", "lua",
        "sql", "toml", "yaml", "yml", "xml",
    ];
    let end = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
    if crate::preview::is_picture(name) {
        "image"
    } else if CODE.contains(&end.as_str()) {
        "code"
    } else if end.is_empty() || matches!(end.as_str(), "exe" | "dll" | "bin" | "zip" | "7z" | "iso" | "dat" | "msi") {
        "file"
    } else {
        "file-text"
    }
}

fn plain(kind: Kind, name: &str, near: &str, verb: &str, icon: Icon, does: Does, key: String) -> Found {
    Found { kind, name: name.into(), near: near.into(), verb: verb.into(), icon, does, key, place: String::new(), when: 0, memory: false }
}

fn windows_settings(a: &App) -> bool {
    const ID: &str = "windows.immersivecontrolpanel";
    a.id.get(..ID.len()).is_some_and(|start| start.eq_ignore_ascii_case(ID))
}

pub(crate) fn app(a: &App, items: &Items) -> Found {
    let (verb, does) = match items.open.get(&a.id) {
        Some(&w) => ("Switch to", Does::Switch(w, a.id.clone())),
        None => ("Open", Does::Deed(Deed::App(a.id.clone()))),
    };
    let lower = a.id.to_ascii_lowercase();
    let settings = windows_settings(a);
    let exe = Path::new(&a.exe).file_name().unwrap_or_default();
    let icon = if lower == "microsoft.windows.explorer" || exe.eq_ignore_ascii_case("explorer.exe") {
        Icon::Basic(Basic::Explorer)
    } else if settings {
        Icon::Basic(Basic::Settings)
    } else if lower.starts_with("microsoft.windowsterminal") || exe.eq_ignore_ascii_case("windowsterminal.exe") {
        Icon::Basic(Basic::Terminal)
    } else {
        Icon::App(a.id.clone())
    };
    let near = if settings { "Windows" } else { "App" };
    plain(Kind::App, &a.name, near, verb, icon, does, format!("app:{}", a.id))
}

fn page(i: usize) -> Found {
    let p = &PAGES[i];
    let link = Deed::Link(format!("ms-settings:{}", p.link));
    let near = if p.link.is_empty() { "Windows" } else { "Windows settings" };
    plain(Kind::Page, p.name, near, "Open", Icon::Shape(icons::shape(p.icon), None), Does::Deed(link), format!("page:{}", p.link))
}

fn thing(t: &Thing) -> Found {
    let icon = Icon::Shape(icons::shape(&t.icon), t.colour);
    let f = plain(Kind::Own, &t.name, &t.near, &t.verb, icon, Does::Thing(t.id.clone()), format!("own:{}", t.id));
    Found { memory: t.memory, ..f }
}

fn project(p: &Project, items: &Items) -> Found {
    let (verb, does) = match (&items.t3, p.link.is_empty()) {
        (Some(app), true) => ("Open T3 Code", Deed::App(app.clone())),
        _ => ("Open in T3", Deed::Link(p.link.clone())),
    };
    let icon = items.t3.clone().map_or(Icon::Shape(icons::shape("code"), None), Icon::App);
    plain(Kind::T3, &p.name, "T3 project", verb, icon, Does::Deed(does), format!("t3:{}", p.id))
}

fn forget() -> Found {
    plain(Kind::Own, FORGET, "Rocker", "Clear", Icon::Shape(icons::shape("x"), None), Does::Forget, String::new())
}

fn sum(s: sums::Sum) -> Found {
    let icon = Icon::Shape(icons::shape(if s.unit { "ruler" } else { "calculator" }), None);
    plain(Kind::Sum, &s.answer, &s.asked, "Copy", icon, Does::Deed(Deed::Copy(s.answer.clone())), String::new())
}

fn direct(typed: &str, items: &Items) -> Option<Found> {
    if typed.is_empty() || typed.contains(char::is_control) { return None; }
    let path = typed.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(typed);
    if Path::new(path).is_absolute() && !path.starts_with(r"\\?\") && !path.starts_with(r"\\.\") && !path.contains('"') {
        return Some(plain(Kind::Direct, path, "Path", "Open", Icon::Basic(Basic::File), Does::Deed(Deed::File(path.into())), String::new()));
    }
    let url = address(typed)?;
    Some(plain(Kind::Direct, typed, items.browser, "Open", Icon::Shape(icons::shape("globe"), None), Does::Deed(Deed::Link(url)), String::new()))
}

/// Only web addresses. A name like notes.txt still looks for a file.
fn address(text: &str) -> Option<String> {
    if !text.contains(['.', ':']) || text.contains(char::is_whitespace) || text.contains(['\\', '"']) { return None; }
    let rest = match text.split_once("://") {
        Some((s, rest)) if s.eq_ignore_ascii_case("https") || s.eq_ignore_ascii_case("http") => rest,
        Some(_) => return None,
        None => text,
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = if let Some(ip) = authority.strip_prefix('[') {
        let (ip, port) = ip.split_once(']')?;
        ip.parse::<std::net::Ipv6Addr>().ok()?;
        if !port.is_empty() { port.strip_prefix(':')?.parse::<u16>().ok()?; }
        ip
    } else {
        let (host, port) = authority.split_once(':').map_or((authority, None), |(h, p)| (h, Some(p)));
        if let Some(port) = port { port.parse::<u16>().ok()?; }
        if host.split('.').any(|s| s.is_empty() || !s.chars().all(|c| c.is_alphanumeric() || c == '-')) { return None; }
        host
    };
    if rest != text { return Some(text.into()); }
    let local = host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok();
    let domain = www(host) || host.rsplit_once('.').is_some_and(|(_, suffix)| matches!(suffix.to_ascii_lowercase().as_str(),
        "com" | "org" | "net" | "edu" | "gov" | "uk" | "io" | "ai" | "dev" | "app" | "co" | "me" | "info" | "test" | "de" | "fr" | "ca" | "au" | "xyz"));
    (local || domain).then(|| format!("{}://{text}", if local { "http" } else { "https" }))
}

pub fn web(typed: &str, items: &Items) -> Found {
    let words = typed.trim();
    let does = Does::Deed(Deed::Web(words.into()));
    plain(Kind::Web, &format!("Search the web for \"{words}\""), items.browser, "Search", Icon::Shape(icons::shape("globe"), None), does, String::new())
}

/// Before he types: what he opens most and lately. When there isn't enough of that yet, what's open now, his own
/// things, and his folders, so it's never empty.
fn lately(names: &Names, items: &Items, used: &Used, home: &Path, now: u64) -> Results {
    const SHOW: usize = 9;
    let mut rows: Vec<Found> = used.best(now).into_iter().filter_map(|key| by_key(key, names, items, home)).take(SHOW).collect();
    let open = items.apps.iter().filter(|a| items.open.contains_key(&a.id)).take(3).map(|a| app(a, items));
    let own = items.things.iter().take(3).map(thing);
    let roots = (0..names.roots().len() as u32).filter(|&i| names.is_here(i as usize)).map(|id| file(names, id, home));
    for f in open.chain(own).chain(roots) {
        if rows.len() < SHOW && !rows.iter().any(|r| r.key == f.key) {
            rows.push(f);
        }
    }
    Results { count: rows.len(), rows }
}

pub fn recent(names: &Names, items: &Items, used: &Used, home: &Path) -> Results {
    let rows: Vec<_> = used.recent().into_iter().filter_map(|(key, when)| {
        let mut found = by_key(key, names, items, home)?;
        found.when = when.min(u32::MAX as u64) as u32;
        Some(found)
    }).take(18).collect();
    Results { count: rows.len(), rows }
}

fn by_key(key: &str, names: &Names, items: &Items, home: &Path) -> Option<Found> {
    let (kind, rest) = key.split_once(':')?;
    match kind {
        "app" => items.apps.iter().find(|a| a.id == rest).map(|a| app(a, items)),
        "page" => PAGES.iter().position(|p| p.link == rest).map(page),
        "own" => items.things.iter().find(|t| t.id == rest).map(thing),
        "t3" => items.projects.iter().find(|p| p.id == rest).map(|p| project(p, items)),
        "file" => names.find(&PathBuf::from(rest)).filter(|&id| names.is_here(names.root_of(id))).map(|id| file(names, id, home)),
        _ => None,
    }
}

#[test]
fn a_project_pick_survives_undo_and_another_upgrade_once() {
    let folder = std::env::temp_dir().join(format!("search-undo-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    let saved = folder.join(crate::used::FILE);
    let projects = [Project { id: "one".into(), name: "Garden".into(), link: "first".into() }];
    let at = 1_800_000_000;
    let mut used = Used::load(saved.clone());
    used.picked("garden", "t3:Garden", at).unwrap();
    used.project_ids(&projects).unwrap();
    used.picked("plans", "t3:one", at).unwrap();
    let weight = used.boost("t3:one", at);
    // 487e9a4 reads the first two score fields and looks up the title.
    let mut old = Used::read_titles(saved.clone());
    let legacy = |key: &str| projects.iter().find(|p| p.name == key.strip_prefix("t3:").unwrap());
    assert_eq!(old.recent(), [("t3:Garden", at)]);
    assert_eq!(old.boost("t3:Garden", at), weight);
    for word in ["garden", "plans"] {
        assert_eq!(legacy(old.preferred(word).unwrap()).unwrap().id, "one");
    }
    // An older writer drops the extra field on its next save.
    old.opened("app:Notebook", at).unwrap();
    let mut back = Used::load(saved);
    back.project_ids(&projects).unwrap();
    back.project_ids(&projects).unwrap();
    assert_eq!(back.boost("t3:one", at), weight);
    assert_eq!(back.boost("t3:Garden", at), 0.0);
    assert_eq!(back.preferred("plans"), Some("t3:one"));
    assert_eq!(back.preferred("garden"), Some("t3:one"));
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn same_title_projects_keep_their_history_when_they_swap_places() {
    use std::fs;
    let folder = std::env::temp_dir().join(format!("search-project-swap-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    let saved = folder.join(crate::used::FILE);
    let names = Names::new(&[]);
    let mut items = Items::default();
    items.projects = vec![
        Project { id: "one".into(), name: "Garden".into(), link: "first".into() },
        Project { id: "two".into(), name: "Garden".into(), link: "second".into() },
    ];
    let keys = |i: &Items| i.projects.iter().map(|p| project(p, i).key).collect::<Vec<_>>();
    assert_eq!(keys(&items), ["t3:one", "t3:two"]);
    let selected = crate::window::Target::from(&project(&items.projects[0], &items));
    let mut used = Used::load(saved.clone());
    let at = 1_800_000_000;
    used.picked("garden", "t3:Garden", at).unwrap();
    let weight = used.boost("t3:Garden", at);
    used.project_ids(&items.projects).unwrap();
    items.projects.swap(0, 1);
    items.projects[1].link = "newer".into();
    let current = |i: &Items| i.projects.iter().map(|p| project(p, i)).collect::<Vec<_>>();
    assert_eq!(selected.position(&current(&items)), Some(1));
    items.projects[1].name = "Garden plans".into();
    assert_eq!(keys(&items), ["t3:two", "t3:one"]);
    let mut back = Used::load(saved);
    back.project_ids(&items.projects).unwrap();
    assert_eq!(back.boost("t3:one", at), weight);
    assert_eq!(back.preferred("garden"), Some("t3:one"));
    assert_eq!(back.recent(), [("t3:one", at)]);
    let rows = recent(&names, &items, &back, &folder).rows;
    assert_eq!(rows[0].name, "Garden plans");
    assert_eq!(rows[0].does, Does::Deed(Deed::Link("newer".into())));
    items.t3 = Some("fixture".into());
    for p in &mut items.projects { p.link.clear(); }
    let rows = current(&items);
    assert_eq!(rows[0].does, rows[1].does);
    let picked = crate::window::Target::from(&rows[1]);
    assert_eq!(picked.position(&rows), Some(1));
    assert_eq!(picked.position(&rows[..1]), None);
    fs::remove_dir_all(folder).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::names::Entry;

    const NOW: u64 = 1_800_000_000;
    const DAY: u64 = 86_400;

    struct Made {
        names: Names,
        folders: HashMap<String, u32>,
    }

    impl Made {
        fn new() -> Made {
            Made { names: Names::new(&[PathBuf::from(r"C:\Made")]), folders: HashMap::from([(String::new(), 0)]) }
        }

        /// This file, last changed that many days ago, and the folders above it.
        fn file(&mut self, path: &str, days: u64) -> &mut Made {
            let (folder, name) = path.rsplit_once('\\').unwrap_or(("", path));
            let at = self.folder(folder);
            self.names.put(at, &Entry { name: name.into(), dir: false, when: (NOW - days * DAY) as u32 });
            self
        }

        fn folder(&mut self, path: &str) -> u32 {
            if let Some(id) = self.folders.get(path) { return *id; }
            let (up, name) = path.rsplit_once('\\').unwrap_or(("", path));
            let up = self.folder(up);
            let id = self.names.put(up, &Entry { name: name.into(), dir: true, when: (NOW - 200 * DAY) as u32 }).0;
            self.folders.insert(path.into(), id);
            id
        }

        fn find(&self, typed: &str) -> Vec<String> {
            let none = Used::load(PathBuf::new());
            let rows = super::find(typed, &self.names, &Items::default(), &none, Path::new(r"C:\Made"), NOW).rows;
            rows.iter().filter_map(|r| Some(r.path()?.strip_prefix(r"C:\Made").ok()?.display().to_string())).collect()
        }
    }

    /// The same names at every depth. The one in the folder he names is the oldest, and the rest are from today.
    fn copies() -> Made {
        let mut made = Made::new();
        for name in ["AGENTS.md", "packing list.txt", "budget.xlsx"] {
            made.file(&format!(r"Projects\{name}"), 400).file(&format!(r"Life\{name}"), 0).file(name, 0);
            for (i, project) in ["trestle", "harbor-map", "quarry", "lantern"].iter().enumerate() {
                made.file(&format!(r"Projects\{project}\{name}"), 40);
                let mut at = format!(r"Projects\{project}");
                for deeper in ["app", "docs", "old", "copy"] {
                    at = format!(r"{at}\{deeper}");
                    made.file(&format!(r"{at}\{name}"), i as u64 % 2);
                }
            }
        }
        made
    }

    #[test]
    fn a_file_right_in_the_folder_he_names_comes_before_ones_far_beneath_it() {
        let made = copies();
        for (typed, wanted) in [
            ("AGENTS.md Projects", r"Projects\AGENTS.md"),
            ("projects agents.md", r"Projects\AGENTS.md"),
            ("projects/agents.md", r"Projects\AGENTS.md"),
            ("agents proj", r"Projects\AGENTS.md"),
            ("budget projects", r"Projects\budget.xlsx"),
            ("packing list projects", r"Projects\packing list.txt"),
            ("AGENTS.md trestle", r"Projects\trestle\AGENTS.md"),
            ("AGENTS.md trestle projects", r"Projects\trestle\AGENTS.md"),
            ("budget harbor-map", r"Projects\harbor-map\budget.xlsx"),
            ("AGENTS.md trestle app", r"Projects\trestle\app\AGENTS.md"),
        ] {
            let found = made.find(typed);
            assert_eq!(found.first().map(String::as_str), Some(wanted), "{typed}: {:?}", &found[..found.len().min(4)]);
        }
    }

    /// Harborview only starts with harbor. The folder that's called that comes first, also one further up, and whichever is newer.
    #[test]
    fn a_folder_he_typed_all_of_comes_before_one_that_only_starts_with_it() {
        for (view, harbor) in [(400, 0), (0, 400), (0, 0)] {
            let mut made = Made::new();
            made.file(r"Other\Harborview\budget.xlsx", view).file(r"Harbor\May\budget.xlsx", harbor);
            for typed in ["budget.xlsx harbor", "harbor budget", "Harbor/budget.xlsx"] {
                assert_eq!(made.find(typed), [r"Harbor\May\budget.xlsx", r"Other\Harborview\budget.xlsx"], "{typed}, {view} and {harbor} days old");
            }
            // He's still typing, and neither is all of it yet. So it's the nearer one.
            assert_eq!(made.find("budget.xlsx harb")[0], r"Other\Harborview\budget.xlsx");
        }
        // All of a name with two words in it is all of it too, however he writes it.
        let mut made = Made::new();
        made.file(r"Life\Harbor Plans\budget.xlsx", 400).file(r"Harbor\Plans for May\budget.xlsx", 0).file(r"Café-Harbor\May\budget.xlsx", 400);
        for typed in ["budget harbor plans", "plans harbor budget.xlsx"] {
            assert_eq!(made.find(typed)[0], r"Life\Harbor Plans\budget.xlsx", "{typed}");
        }
        made.file(r"Café-Harbors\budget.xlsx", 0);
        assert_eq!(made.find("budget cafe harbor")[0], r"Café-Harbor\May\budget.xlsx");
        // Its marks are his to type, to leave out, or to put a space for. The other file is older, in folders with the same words.
        for (folder, typed, apart) in [
            ("Studio 3.1", ["studio 3.1", "studio 3 1", "3.1 studio"], r"Studio\3.1"),
            ("Harbor-Plans 2026", ["harbor-plans 2026", "harbor plans 2026", "2026 harbor-plans"], r"Harbor-Plans\2026"),
            ("Studio_3.1 (old)", ["studio 3.1 old", "studio_3.1 old", "old 3.1 studio"], r"Studio\old\3.1"),
            ("#harbor 3.1", ["#harbor 3.1", "harbor 3.1", "harbor 3 1"], r"harbor\3.1"),
        ] {
            let mut made = Made::new();
            made.file(&format!(r"{folder}\plan.txt"), 0).file(&format!(r"{apart}\plan.txt"), 400);
            for typed in typed {
                assert_eq!(made.find(&format!("plan.txt {typed}"))[0], format!(r"{folder}\plan.txt"), "{typed}");
            }
        }
        // A folder above that he typed all of counts, also when a nearer one only starts with it.
        let mut made = Made::new();
        made.file(r"Harbor\Harborview\budget.xlsx", 400).file(r"Other\Harborview\budget.xlsx", 0);
        assert_eq!(made.find("budget harbor")[0], r"Harbor\Harborview\budget.xlsx");
    }

    /// Few files, and one fits: then he hasn't mistyped, also while he's still typing the folder.
    #[test]
    fn half_a_folder_isnt_taken_for_a_slip() {
        let mut made = Made::new();
        made.file(r"Life\Harborview\budget.txt", 0).file(r"Life\budget harp.txt", 0);
        assert_eq!(made.find("budget harb"), [r"Life\Harborview\budget.txt"]);
    }

    /// A word in the file's own name still beats one in its folder, however new the other file is.
    #[test]
    fn a_word_in_the_name_beats_one_in_the_folder() {
        let mut made = Made::new();
        made.file(r"Life\plan garden.txt", 400).file(r"Life\garden\plan harbor.txt", 0);
        assert_eq!(made.find("plan garden"), [r"Life\plan garden.txt", r"Life\garden\plan harbor.txt"]);
        made.file(r"Life\harbor-sketch.txt", 400).file(r"Life\panel-sketch\harbor.txt", 0);
        assert_eq!(made.find("harbor sketch"), [r"Life\harbor-sketch.txt", r"Life\panel-sketch\harbor.txt"]);
    }

    /// What he's opened before is scored by itself, and it has to get the very same.
    #[test]
    fn one_file_by_itself_gets_what_it_gets_among_all_of_them() {
        let made = copies();
        for typed in ["AGENTS.md Projects", "agents trestle projects", "budget app harbor", "list copy docs projects", "packing proj trestle old", "packing list", "list packing", "agents", "agents md trestle app docs old copy projects made budget", "budget harbor", "list harbor map", "agents trest project app"] {
            let q = Query::new(typed).unwrap();
            let all = look(&q, &made.names, NOW, Care::Short).0;
            assert!(!all.is_empty(), "{typed}");
            for (s, id) in all {
                let by_itself = alone(&q, &made.names, id, NOW, &PARTLY);
                assert!((s - by_itself).abs() < 0.001, "{typed}: {s} and {by_itself} for {}", made.names.path(id).display());
            }
        }
    }

    /// Made-up names only: the words, the folders, and the dates all come from a fixed run of numbers.
    fn many(count: usize) -> (Made, Vec<String>) {
        const WORDS: [&str; 48] = [
            "app", "source", "design", "notes", "report", "budget", "garden", "harbor", "lantern", "trestle", "quarry", "paper", "tides", "assets",
            "images", "sounds", "tests", "tools", "drafts", "old", "copy", "backup", "release", "build", "config", "data", "index", "main", "window",
            "theme", "travel", "recipes", "letters", "invoices", "photos", "summer", "winter", "meeting", "minutes", "plan", "sketch", "logo",
            "poster", "music", "script", "module", "panel", "archive",
        ];
        const USUAL: [&str; 8] = ["README.md", "AGENTS.md", "index.js", "package.json", "main.rs", "notes.txt", "config.toml", "LICENSE"];
        const ENDS: [&str; 8] = ["md", "txt", "rs", "png", "pdf", "json", "xlsx", "js"];
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut roll = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let mut made = Made::new();
        let mut folders: Vec<String> = ["Projects", "Letters", "Documents", "Downloads", "Workshop"].map(String::from).into();
        let mut files = Vec::new();
        while made.names.len() < count {
            // Mostly under what's there already, so some of it goes a long way down.
            let up = if roll(3) == 0 { roll(folders.len().min(200)) } else { roll(folders.len()) };
            let mut name = WORDS[roll(48)].to_owned();
            if roll(3) == 0 { name = format!("{name}-{}", WORDS[roll(48)]); }
            let folder = format!(r"{}\{name}", folders[up]);
            if made.folders.contains_key(&folder) || folder.matches('\\').count() > 11 { continue; }
            made.folder(&folder);
            for _ in 0..3 + roll(14) {
                let name = match roll(5) {
                    0 => USUAL[roll(8)].into(),
                    1 => format!("{} {}.{}", WORDS[roll(48)], roll(400), ENDS[roll(8)]),
                    2 => format!("{}-{}.{}", WORDS[roll(48)], WORDS[roll(48)], ENDS[roll(8)]),
                    _ => format!("{}.{}", WORDS[roll(48)], ENDS[roll(8)]),
                };
                let days = if roll(5) == 0 { roll(4) } else { roll(900) };
                made.file(&format!(r"{folder}\{name}"), days as u64);
                files.push(format!(r"{folder}\{name}"));
            }
            folders.push(folder);
        }
        // Some of the usual names right in the top folders too, as old as anything.
        for (i, top) in folders[..60].iter().enumerate() {
            made.file(&format!(r"{top}\{}", USUAL[i % 8]), 300);
            files.push(format!(r"{top}\{}", USUAL[i % 8]));
        }
        (made, files)
    }

    /// SEARCH_ORDER_TO=FILE cargo test ... -- --ignored what_a_folder. Compare the file with one from other code.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn what_a_folder_word_moves_and_costs() {
        use std::fmt::Write;
        let (made, files) = many(600_000);
        // As it's really kept: saved, and read back.
        let saved = std::env::temp_dir().join(format!("desk-search-order-{}.bin", std::process::id()));
        made.names.save(&saved).unwrap();
        let made = Made { names: Names::load(&saved, &[PathBuf::from(r"C:\Made")]).unwrap(), folders: HashMap::new() };
        let mut out = String::new();
        let mut asks: Vec<(&str, String, &str)> = Vec::new();
        for f in files[files.len() - 60..].iter().chain(files.iter().step_by(files.len() / 90)) {
            let parts: Vec<&str> = f.rsplit('\\').collect();
            asks.push(("name", parts[0].into(), f));
            asks.push(("name and its folder", format!("{} {}", parts[0], parts[1]), f));
            asks.push(("stem and its folder", format!("{} {}", parts[0].split('.').next().unwrap(), parts[1]), f));
            if parts.len() > 2 {
                asks.push(("name and the folder above", format!("{} {}", parts[0], parts[2]), f));
                asks.push(("name and two folders", format!("{} {} {}", parts[0], parts[1], parts[2]), f));
            }
        }
        // Two or three words that are all in one name, the way most searches go.
        for f in files.iter().filter(|f| f.rsplit('\\').next().unwrap().contains(['-', ' '])).step_by(files.len() / 400) {
            let name = f.rsplit('\\').next().unwrap();
            asks.push(("words in one name", name.split(['-', ' ', '.']).take(2).collect::<Vec<_>>().join(" "), f));
            asks.push(("and its ending", name.replace(['-', '.'], " "), f));
        }
        let mut times: HashMap<&str, Vec<f64>> = HashMap::new();
        for (kind, typed, wanted) in &asks {
            let from = std::time::Instant::now();
            let mut found = made.find(typed);
            let mut least = from.elapsed().as_secs_f64() * 1000.0;
            for _ in 0..2 {
                let from = std::time::Instant::now();
                found = made.find(typed);
                least = least.min(from.elapsed().as_secs_f64() * 1000.0);
            }
            times.entry(kind).or_default().push(least);
            let at = found.iter().position(|f| f == wanted).map_or(0, |i| i + 1);
            writeln!(out, "{kind}\t{typed}\t{wanted}\t{at}\t{}", found[..found.len().min(9)].join("|")).unwrap();
        }
        let names = made.names.len();
        drop(made);
        std::fs::remove_file(saved).unwrap();
        if let Some(to) = std::env::var_os("SEARCH_ORDER_TO") { std::fs::write(to, out).unwrap(); }
        for (kind, mut t) in times {
            t.sort_by(f64::total_cmp);
            println!("{names} names, {kind}: middle {:.1} ms, slowest {:.1} ms, of {}", t[t.len() / 2], t[t.len() - 1], t.len());
        }
    }
}
