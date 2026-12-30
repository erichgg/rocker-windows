//! Roots explicitly selected in Map. Paths stay local and never become IDs.
use super::*;
use std::os::windows::fs::MetadataExt;

pub(super) fn home() -> io::Result<PathBuf> {
    std::env::var_os("USERPROFILE").map(PathBuf::from).filter(|p| p.is_absolute())
        .ok_or(io::ErrorKind::NotFound.into())
}

fn file_name(home: &Path) -> PathBuf {
    remembered::folder(home).join("folders.json")
}

pub(super) fn local(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let mut parts = path.components();
    matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        && parts.next() == Some(Component::RootDir)
        && path.file_name().is_some()
        && parts.all(|p| matches!(p, Component::Normal(n) if n.to_str().is_some_and(|s|
            !s.ends_with([' ', '.']) && !s.contains(':') && !s.chars().any(char::is_control))))
}

pub(super) fn read(home: &Path) -> io::Result<Vec<PathBuf>> {
    let text = match fs::read_to_string(file_name(home)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        other => other?,
    };
    let mut paths: Vec<PathBuf> = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|_| io::ErrorKind::InvalidData)?;
    if !paths.iter().all(|p| local(p)) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut seen = HashSet::new();
    paths.retain(|p| seen.insert(records::norm(p)));
    Ok(paths)
}

/// The list shared with Library, including drives which may be offline today.
pub fn folders() -> io::Result<Vec<PathBuf>> {
    read(&home()?)
}

pub(super) fn update(home: &Path, path: &Path, add: bool) -> io::Result<()> {
    let path = PathBuf::from(path.to_str().ok_or(io::ErrorKind::InvalidInput)?.trim_start_matches(r"\\?\"));
    if !local(&path) || !path.file_name().and_then(|n| n.to_str()).is_some_and(records::safe) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let key = records::norm(&path);
    if add {
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_dir() || meta.file_attributes() & 0x400 != 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if t3::policy(home).map_or(true, |(_, p)| p.private_path(home, &key)) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    // Read under the writer's lock. A corrupt file is never silently replaced.
    atomic(&file_name(home), |out| {
        let mut paths = read(home)?;
        let same = |p: &PathBuf| records::norm(p) == key;
        if add {
            if !paths.iter().any(same) { paths.push(path) }
        } else {
            paths.retain(|p| !same(p));
        }
        serde_json::to_writer_pretty(out, &paths).map_err(io::Error::other)
    })
}

pub fn add_folder(path: &Path) -> io::Result<()> {
    update(&home()?, path, true)
}

/// Forget a selection, even if the folder was moved or the drive disconnected.
pub fn remove_folder(path: &Path) -> io::Result<()> {
    update(&home()?, path, false)
}

// Refreshed by the same policy reads that validate each published map. Filtering
// a tree or a page of Library results must not open a file for every row.
type Filter = Arc<dyn Fn(&str) -> bool + Send + Sync>;
static FILTER: std::sync::RwLock<Option<Filter>> = std::sync::RwLock::new(None);

pub(super) fn remember(home: &Path, privacy: Option<&t3::Privacy>) {
    if std::env::var_os("USERPROFILE").is_none_or(|p| Path::new(&p) != home) {
        return;
    }
    let home = home.to_owned();
    let privacy = privacy.cloned();
    let filter = move |paths: &str| privacy.as_ref().is_none_or(|policy|
        paths.lines().any(|p| policy.private_path(&home, p)));
    *FILTER.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(filter));
}

/// Take a consistent, fresh set of rules at the start of a scan.
/// A true result means the path is private and must be skipped.
pub fn path_filter() -> impl Fn(&str) -> bool + Send + Sync + 'static {
    let rules = home().ok().and_then(|home| {
        let (_, policy) = t3::policy(&home).ok()?;
        Some((home, policy))
    });
    move |paths: &str| rules.as_ref().is_none_or(|(home, policy)|
        paths.lines().any(|p| policy.private_path(home, p)))
}

/// Fast per-row check. The watcher and save validation refresh FILTER.
pub fn private_path(paths: &str) -> bool {
    let filter = FILTER.read().unwrap_or_else(|e| e.into_inner()).clone();
    filter.map_or_else(|| path_filter()(paths), |f| f(paths))
}
