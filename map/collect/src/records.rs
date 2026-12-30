use super::*;
use chrono::{Local, NaiveDateTime};
use sha2::{Digest, Sha256};
use std::os::windows::fs::MetadataExt;

pub(super) type Roots = BTreeMap<String, PathBuf>;

// A title can discuss sign-in. File paths still use the stricter safe() below.
pub(super) fn title(s: &str) -> bool {
    if s.trim().is_empty()
        || s.len() > 256
        || s.chars().any(char::is_control)
        || s.contains("://")
        || s.contains(" --")
        || s.contains("-----BEGIN")
    {
        return false;
    }
    let lower = s.to_lowercase();
    if ["ghp_", "github_pat_", "bearer ", "xoxb-", "xoxp-"]
        .iter()
        .any(|pattern| lower.contains(pattern))
    {
        return false;
    }
    let words: Vec<_> = lower.split_whitespace().collect();
    for (n, w) in words.iter().enumerate() {
        if (w.len() >= 12 && ["sk-", "akia", "eyjh"].iter().any(|p| w.starts_with(p)))
            || w.split(|c: char| !c.is_ascii_alphanumeric()).any(|s| {
                s.len() >= 32
                    || ((4..=8).contains(&s.len())
                        && s.bytes().all(|b| b.is_ascii_digit())
                        && (s.len() == 6
                            || words
                                .iter()
                                .any(|x| matches!(*x, "otp" | "code" | "pin" | "password"))))
            })
        {
            return false;
        }
        for key in [
            "password", "passwd", "secret", "login", "code", "pin", "token", "key", "otp",
        ] {
            if w.contains(&format!("{key}="))
                || w.contains(&format!("{key}:"))
                || (w == &key
                    && words
                        .get(n + 1)
                        .is_some_and(|s| matches!(*s, "=" | ":" | "is" | "was")))
            {
                return false;
            }
        }
    }
    true
}

pub(super) fn safe(s: &str) -> bool {
    if s.trim().is_empty()
        || s.chars().any(char::is_control)
        || s.len() > 256
        || s.contains("://")
        || s.contains(" --")
        || s.contains('=')
        || s.contains("-----BEGIN")
    {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    if lower.split_whitespace().any(|w| w.starts_with("sk-"))
        || [
            "sign-in",
            "sign in",
            "signin",
            "id_rsa",
            "id_ed25519",
            "api_key",
            "api-key",
            "ghp_",
            "github_pat_",
            "bearer ",
        ]
        .iter()
        .any(|term| lower.contains(term))
    {
        return false;
    }
    !lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| {
            word.len() >= 40
                || matches!(
                    word,
                    "env"
                        | "key"
                        | "keys"
                        | "login"
                        | "logins"
                        | "credentials"
                        | "credential"
                        | "secrets"
                        | "secret"
                        | "token"
                        | "tokens"
                        | "passwd"
                        | "password"
                        | "passwords"
                        | "cookies"
                        | "auth"
                        | "oauth"
                        | "sessionstore"
                        | "pem"
                        | "pfx"
                        | "p12"
                        | "kdbx"
                        | "ssh"
                        | "gnupg"
                )
        })
}
pub(super) fn project(s: &str) -> String {
    format!("root:{}", s.to_lowercase())
}
pub(super) fn norm(p: &Path) -> String {
    p.to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_lowercase()
}
fn local_time(s: &str, fmt: &str) -> Read<i64> {
    NaiveDateTime::parse_from_str(s, fmt)
        .ok()
        .and_then(|d| d.and_local_timezone(Local).single())
        .map(|d| d.timestamp())
        .ok_or_else(|| INVALID.into())
}
pub(super) fn date(s: &str) -> Read<i64> {
    if let Ok(t) = chrono::DateTime::parse_from_rfc3339(s) {
        return Ok(t.timestamp());
    }
    local_time(s, "%Y-%m-%dT%H:%M:%S")
}

fn dirs(path: &Path) -> Read<Vec<String>> {
    let mut names = Vec::new();
    for e in fs::read_dir(path).map_err(error)? {
        let e = e.map_err(error)?;
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !safe(&name) || rocker::skip(&name) {
            continue;
        }
        if e.file_type().map_err(error)?.is_dir()
            && e.metadata().map_err(error)?.file_attributes() & 0x400 == 0
        {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

pub(super) fn directories(r: &mut Refresh, home: &Path, privacy: Option<&t3::Privacy>) -> Roots {
    let base = home.join("Projects");
    let catalog = remembered::folder(home).join("sources/PROJECTS.md");
    // A legacy project catalog opts in to its sibling project directories.
    // Without one, only explicit selections are walked.
    r.read("projects", "Selected folders", 0, &[], |b| {
        let Some(policy) = privacy else { return Ok(()) };
        let mut seen = HashSet::new();
        let imported = if catalog.is_file() && base.is_dir() {
            dirs(&base)?.into_iter().map(|n| base.join(n)).collect::<Vec<_>>()
        } else { vec![] };
        for (path, selected) in imported.into_iter().map(|p| (p, false))
            .chain(folders::read(home).map_err(error)?.into_iter().map(|p| (p, true))) {
            let Some(name) = path.file_name().and_then(|n| n.to_str()).filter(|n| safe(n)) else { continue };
            let key = norm(&path);
            if !seen.insert(key.clone()) || policy.private_path(home, &key)
                || !fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0) {
                continue;
            }
            let id = if selected { format!("root:chosen:{}", checksum(key.as_bytes())) } else { project(name) };
            b.path(id.clone(), path.to_string_lossy().into_owned());
            let root = b.thing(id, "projects", "folder", name, "present");
            if selected { root.add("selected", true) }
        }
        Ok(())
    });
    let roots: Roots = r.current["projects"].data.paths.iter()
        .map(|(id, p)| (id.clone(), PathBuf::from(p))).collect();
    for (id, p) in &roots {
        let key = format!("folders:{id}");
        r.read(&key, "Direct project folders", 0, std::slice::from_ref(p), |b| {
            for n in dirs(p)? {
                let child = p.join(&n);
                if privacy.is_none_or(|policy| policy.private_path(home, &child.to_string_lossy())) { continue }
                b.path(format!("folder:{id}/{n}"), child.to_string_lossy().into_owned());
                b.thing(format!("folder:{id}/{n}"), id, "folder", &n, "present");
            }
            Ok(())
        });
    }
    roots
}

fn catalog(b: &mut Batch, p: &Path) -> Read<()> {
    let s = file(p)?.replace("\r\n", "\n");
    let part = s
        .split_once("\n## Projects\n")
        .ok_or(INVALID)?
        .1
        .split("\n## ")
        .next()
        .ok_or(INVALID)?;
    for line in part.lines().filter(|l| l.starts_with("| \u{60}")) {
        let fields: Vec<_> = line.split('|').map(str::trim).collect();
        if fields.len() < 5 {
            return Err(INVALID.into());
        }
        let name = fields[1]
            .trim_matches('\u{60}')
            .rsplit(['\\', '/'])
            .next()
            .ok_or(INVALID)?;
        let id = project(name);
        b.fact(&id, "catalog_name", name);
        if safe(fields[2]) {
            b.fact(&id, "description", fields[2]);
        }
        if safe(fields[3]) {
            b.fact(&id, "guessed_status", fields[3]);
        }
        if let Some(day) = fields[3]
            .strip_prefix("Paused by ")
            .and_then(|s| s.split_once(", "))
            .and_then(|(_, v)| chrono::NaiveDate::parse_from_str(v, "%d %b %Y").ok())
        {
            b.fact(&id, "paused_on", day.to_string());
        }
    }
    Ok(())
}

fn registry(b: &mut Batch, p: &Path) -> Read<()> {
    for row in json_file(p)?["tools"].as_array().ok_or(INVALID)?.iter() {
        let title = row["name"].as_str().ok_or(INVALID)?;
        if safe(title) {
            if let Some(path) = row["path"].as_str() {
                b.path(format!("tool:{title}"), path.into());
            }
            b.thing(
                format!("tool:{title}"),
                "tools",
                "tool",
                title,
                "registered",
            );
        }
    }
    Ok(())
}

fn knowledge(b: &mut Batch, p: &Path) -> Read<()> {
    let s = file(p)?.replace("\r\n", "\n");
    let part = s.split("\n## ").nth(1).ok_or(INVALID)?;
    for row in part.lines().filter(|l| l.starts_with("| ")).skip(1) {
        let title = row.split('|').nth(1).ok_or(INVALID)?.trim();
        if safe(title) {
            b.thing(
                format!("knowledge:{title}"),
                "tools",
                "knowledge",
                title,
                "indexed",
            );
        }
    }
    Ok(())
}

fn finds(b: &mut Batch, p: &Path, private: &str) -> Read<()> {
    for (key, f) in json_file(p)?["finds"].as_object().ok_or(INVALID)? {
        let project_name = f["project"].as_str().ok_or(INVALID)?;
        if project_name.eq_ignore_ascii_case(private)
            || project_name.contains(['\\', '/'])
            || f["from"]
                .as_str()
                .is_some_and(|s| s.split(['\\', '/']).any(|p| p.eq_ignore_ascii_case(private)))
        {
            continue;
        }
        let decision = &f["decision"];
        let reason = decision["why"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty());
        let rejected = (decision["state"] == "down" && reason)
            || (f["verdict"] == "ours"
                && f["proof"].as_str().is_some_and(|s| !s.trim().is_empty()));
        let stated = f["home"]
            .as_str()
            .or_else(|| decision["home"].as_str())
            .unwrap_or("");
        let home = match stated {
            "turned down" if !reason && !rejected => "",
            h if !h.is_empty() && HOMES.contains(&h) => h,
            _ if rejected => "turned down",
            _ => "",
        };
        let name = key.rsplit(':').next().unwrap_or(key).replace('-', " ");
        let title = if title(&name) { &name } else { "Find" };
        let id = format!("find:{}", checksum(key.as_bytes()));
        if let Some(path) = f["from"].as_str().filter(|s| Path::new(s).is_absolute()) {
            b.origins.push((id.clone(), tree::path_key(path)));
            b.path(id.clone(), path.into());
        }
        let t = b.thing(
            id,
            &project(project_name),
            "find",
            title,
            if home.is_empty() {
                "not sorted"
            } else {
                "sorted"
            },
        );
        t.add("home", home);
        // A closed check keeps its day in the list, but nobody has to look at it then.
        if let Some(day) = decision["until"]
            .as_str()
            .filter(|_| decision["closed"].is_null())
            .filter(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok())
        {
            t.add("review_on", day);
        }
        // A judged find's result is its verdict, and a measured one's is what the numbers said. Only accepted result labels.
        let result = &f["result"];
        let judged = result["kind"] == "judged";
        let words: &[&str] = if judged {
            &["keep", "take it out"]
        } else {
            &["helped", "no difference", "worse"]
        };
        let outcome = result[if judged { "verdict" } else { "said" }].as_str();
        if let Some(outcome) = outcome.filter(|s| words.contains(s)) {
            t.add("result", outcome);
            if judged {
                t.add("result_kind", "judged");
            }
        }
    }
    Ok(())
}

fn waiting(b: &mut Batch, p: &Path) -> Read<()> {
    let data = json_file(p)?;
    b.time = data["at"].as_f64().ok_or(INVALID)? as i64;
    let mut total = 0;
    for (key, row) in data["projects"].as_object().ok_or(INVALID)? {
        let n = row["count"].as_u64().ok_or(INVALID)?;
        b.fact(&project(key), "waiting_finds", n);
        total += n;
    }
    b.fact("pc", "waiting_finds", total);
    Ok(())
}

fn health(b: &mut Batch, p: &Path) -> Read<()> {
    let state = json_file(p)?;
    b.time = state["last_run"].as_f64().ok_or(INVALID)? as i64;
    b.fact(
        "pc",
        "open_health_categories",
        state["open"].as_object().ok_or(INVALID)?.len(),
    );
    Ok(())
}
fn programs(b: &mut Batch, p: &Path) -> Read<()> {
    let state = json_file(p)?;
    b.time = state["monthly_at"].as_f64().ok_or(INVALID)? as i64;
    for n in state["monthly_apps"].as_array().ok_or(INVALID)?.iter() {
        let name = n.as_str().ok_or(INVALID)?;
        if safe(name) {
            b.thing(
                format!("program:{name}"),
                "programs",
                "program",
                name,
                "recorded",
            );
        }
    }
    Ok(())
}
fn sizes(b: &mut Batch, paths: &[PathBuf], home: &Path, roots: &Roots) -> Read<()> {
    for p in paths.iter().rev() {
        let s = file(p)?;
        let Some(done) = s.lines().last().and_then(|l| l.strip_prefix("DONE ")) else {
            continue;
        };
        b.time = local_time(done, "%Y-%m-%d %H:%M:%S")?;
        b.fact(
            "pc",
            "size_snapshot",
            json!({"date":done,"warning":"Some folders have moved since this snapshot."}),
        );
        let mut ids: HashMap<_, _> = roots.iter().map(|(id, p)| (norm(p), id.as_str())).collect();
        for (sub, id) in [
            ("Projects", "projects"),
        ] {
            ids.insert(norm(&home.join(sub)), id);
        }
        for line in s.lines() {
            let Some((size, rest)) = line.trim().split_once(" GB ") else {
                continue;
            };
            let Some(i) = rest.find(":\\").and_then(|i| i.checked_sub(1)) else {
                continue;
            };
            let Some(path) = rest.get(i..) else { continue };
            if let Some(&id) = ids.get(&norm(Path::new(path))) {
                b.fact(id, "size_gb", size.parse::<f64>().map_err(|_| INVALID)?);
            }
        }
        return Ok(());
    }
    Err("No complete snapshot".into())
}

fn list(parent: &Path, start: &str, end: &str) -> Vec<PathBuf> {
    let mut paths: Vec<_> = fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let n = entry.file_name();
            let name = n.to_str()?;
            (name.starts_with(start) && name.ends_with(end)).then(|| entry.path())
        })
        .collect();
    paths.sort();
    paths
}

pub(super) fn gather(r: &mut Refresh, home: &Path, pc: &Path, tools: &Path, roots: &Roots, privacy: Option<&t3::Privacy>) {
    if !tools.try_exists().unwrap_or(true) || privacy.is_none() {
        for key in ["catalog", "finds"] { r.absent(key, "Optional local records") }
        return;
    }
    let private = privacy.unwrap().folder();
    r.record(
        "catalog",
        "PROJECTS.md",
        7 * DAY,
        &tools.join("PROJECTS.md"),
        catalog,
    );
    r.record(
        "registry",
        "registry.json",
        7 * DAY,
        &tools.join("registry.json"),
        registry,
    );
    r.record(
        "knowledge",
        "KNOWLEDGE.md",
        7 * DAY,
        &tools.join("KNOWLEDGE.md"),
        knowledge,
    );
    r.record(
        "finds",
        "library/finds.json",
        21600,
        &tools.join("library/finds.json"),
        |b, p| finds(b, p, private),
    );
    r.record(
        "waiting",
        "library/finds-open.json",
        21600,
        &tools.join("library/finds-open.json"),
        waiting,
    );
    let watch = pc.join("leak-watch/state.json");
    r.record("health", "leak-watch/state.json", 1200, &watch, health);
    r.record(
        "programs",
        "leak-watch/state.json monthly_apps",
        31 * DAY,
        &watch,
        programs,
    );
    let snapshots = list(&pc.join("disk-growth"), "snapshot-", ".txt");
    r.read(
        "sizes",
        "disk-growth newest DONE snapshot",
        8 * DAY,
        &snapshots,
        |b| sizes(b, &snapshots, home, roots),
    );
    backups(r, pc, private);
}

fn pass(pack: &Path, private: &str) -> Read<Option<(i64, HashSet<String>)>> {
    let check = pack.join("CHECK-RESULT.txt");
    if !check.try_exists().map_err(error)? {
        return Ok(None);
    }
    let text = file(&check)?;
    let Some(last) = text.lines().last().and_then(|l| l.strip_prefix("PASS ")) else {
        return Ok(None);
    };
    let checked = local_time(last.split(',').next().ok_or(INVALID)?, "%Y-%m-%d %H:%M")?;
    let sums = fs::read(pack.join("PACK-CHECKSUMS.sha256")).map_err(error)?;
    let prefix = format!("checked pack {} against deny list ", checksum(&sums));
    if !text.lines().any(|line| line.starts_with(&prefix)) {
        return Ok(None);
    }
    let mut covered = HashSet::new();
    for row in std::str::from_utf8(&sums).map_err(|_| INVALID)?.lines() {
        let Some((sha, name)) = row.split_once("  manifests/") else {
            continue;
        };
        if name.contains(['\\', '/']) || !pack.join("manifests").join(name).is_file() {
            continue;
        }
        let bare = name
            .strip_prefix("bundles_")
            .and_then(|n| n.strip_suffix(".refs.json"))
            .or_else(|| {
                name.strip_prefix("files_")
                    .and_then(|n| n.strip_suffix(".sha256"))
            });
        let Some(n) = bare else { continue };
        if n == "projects-without-git" {
            let manifest = fs::read(pack.join("manifests").join(name)).map_err(error)?;
            if checksum(&manifest) != sha {
                return Err("project manifest changed".into());
            }
            for row in std::str::from_utf8(&manifest).map_err(|_| INVALID)?.lines() {
                if let Some((_, tail)) = row.split_once("  Projects/") {
                    if let Some((folder, _)) = tail.split_once('/') {
                        covered.insert(project(folder));
                    }
                }
            }
        } else if !n.eq_ignore_ascii_case(private) && safe(n) {
            covered.insert(project(n));
        }
    }
    Ok(Some((checked, covered)))
}

fn checked(b: &mut Batch, packs: &[PathBuf], private: &str) -> Read<()> {
    let mut seen = HashSet::new();
    for p in packs.iter().rev() {
        let Some((at, ids)) = pass(p, private)? else { continue };
        let name = p.file_name().and_then(|s| s.to_str()).ok_or(INVALID)?;
        if seen.insert("pc".to_string()) {
            b.time = at;
            b.fact("pc", "local_pack", name);
        }
        for id in ids {
            if seen.insert(id.clone()) {
                b.fact(&id, "local_pack", name);
                b.facts.last_mut().unwrap().1.time = at;
            }
            // Retained only within this refresh for matching separate receipts.
            b.members.entry(name.into()).or_default().insert(id);
        }
    }
    if !seen.contains("pc") {
        return Err("No matching passed pack".into());
    }
    Ok(())
}

fn receipt(b: &mut Batch, p: &Path, field: &str) -> Read<()> {
    let receipt = json_file(p)?;
    let pack = receipt["pack"].as_str().filter(|s| safe(s) && s.starts_with("lasting-copy-")).ok_or(INVALID)?;
    b.time = date(receipt["verified_at"].as_str().ok_or(INVALID)?)?;
    b.fact("pc", field, pack);
    Ok(())
}

fn individual(b: &mut Batch, p: &Path) -> Read<()> {
    let rows = json_file(p)?;
    let mut latest = 0;
    for (name, row) in rows.as_object().ok_or(INVALID)? {
        let at = date(row["verified_at"].as_str().ok_or(INVALID)?)?;
        latest = latest.max(at);
        let group = if name.starts_with("outside-git-") {
            "Outside git"
        } else if name.starts_with("untracked-art-") {
            "Untracked art"
        } else {
            "Individual download"
        };
        let t = b.thing(
            format!("download:{}", checksum(name.as_bytes())),
            "archives",
            "download",
            group,
            "verified",
        );
        t.time = at;
    }
    if latest > 0 {
        b.time = latest
    }
    Ok(())
}

fn weekly(b: &mut Batch, p: &Path) -> Read<()> {
    let text = file(p)?;
    let when = text
        .lines()
        .rev()
        .find(|s| s.ends_with("the same when downloaded"))
        .and_then(|s| s.get(..19))
        .ok_or("no download evidence in weekly log")?;
    b.time = local_time(when, "%Y-%m-%d %H:%M:%S")?;
    b.fact("pc", "weekly_item_download_at", b.time);
    Ok(())
}

fn backups(r: &mut Refresh, pc: &Path, private: &str) {
    let packs: Vec<_> = list(&pc.join("packs"), "lasting-copy-", "")
        .into_iter()
        .filter(|p| {
            p.is_dir()
                && p.file_name()
                    .and_then(|s| s.to_str())
                    .and_then(|s| s.strip_prefix("lasting-copy-"))
                    .is_some_and(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok())
        })
        .collect();
    let paths: Vec<_> = packs
        .iter()
        .flat_map(|p| {
            [
                "CHECK-RESULT.txt",
                "PACK-CHECKSUMS.sha256",
                "manifests",
                "manifests/files_projects-without-git.sha256",
            ]
            .map(|n| p.join(n))
        })
        .collect();
    r.read(
        "local",
        "packs/lasting-copy-*/CHECK-RESULT.txt, checksum list and manifests",
        8 * DAY,
        &paths,
        |b| checked(b, &packs, private),
    );
    for (key, field) in [("download", "downloaded_pack"), ("listed", "listed_pack")] {
        r.record(key, "Pack receipt", 8 * DAY, &pc.join(format!("{key}.json")), |b, p| receipt(b, p, field));
    }
    r.record("individual", "Backup receipts", 8 * DAY, &pc.join("verified.json"), individual);
    r.record("weekly", "Backup log", 8 * DAY, &pc.join("weekly.log"), weekly);
    for key in ["download", "listed"] {
        let first = r.current[key].data.facts.first().cloned();
        if let Some((_, f)) = first {
            let matching = r.current["local"]
                .data
                .members
                .get(f.value.as_str().unwrap_or(""))
                .cloned()
                .unwrap_or_default();
            let data = &mut r.current.get_mut(key).unwrap().data;
            data.facts.truncate(1);
            for id in matching {
                data.facts.push((id, f.clone()));
            }
        }
    }
}

pub(super) fn checksum(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(super) fn commits(r: &mut Refresh, roots: &Roots, lane: usize) {
    for (id, p) in roots.iter().skip(lane).step_by(2) {
        let git = p.join(".git");
        let refs = [
            "HEAD",
            "logs/HEAD",
            "refs/heads",
            "packed-refs",
            "refs/remotes/origin/main",
            "logs/refs/remotes/origin/main",
        ]
        .map(|name| git.join(name));
        // Worktrees have a pointer file instead of this layout. Recheck them directly.
        let paths = if git.is_file() { &[][..] } else { &refs[..] };
        r.read(
            &format!("git:{id}"),
            "git log --no-walk HEAD and origin/main",
            3600,
            paths,
            |b| system::git(b, id, p),
        );
    }
}
