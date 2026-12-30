use super::*;
use records::{Roots, norm, project, safe};
use std::ffi::CString;

fn queue(b: &mut Batch, bytes: &[u8]) -> Read<()> {
    let reply =
        rocker::Jobs::read(std::str::from_utf8(bytes).map_err(|_| INVALID)?).ok_or(INVALID)?;
    b.time = reply.at.filter(|&n| n > 0).ok_or(INVALID)? as i64;
    let mut seen = HashSet::new();
    for job in reply.jobs {
        let state = match job.state.as_deref() {
            Some("waiting") => "waiting",
            Some("running") if job.paused == Some(true) => "paused",
            Some("running") => "running",
            _ => return Err(INVALID.into()),
        };
        if job.id.is_empty()
            || !job
                .id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            || !seen.insert(job.id.clone())
        {
            return Err(INVALID.into());
        }
        let owner = job
            .project
            .as_deref()
            .filter(|s| safe(s))
            .map(project)
            .unwrap_or_else(|| "projects".into());
        let name = job
            .name
            .as_deref()
            .filter(|s| records::title(s) && !s.contains(['\\', '/']));
        let t = b.thing(
            format!("job:{}", job.id),
            &owner,
            "job",
            name.unwrap_or("Job"),
            state,
        );
        if let Some(why) = job
            .why
            .as_deref()
            .filter(|s| name.is_some() && records::title(s) && !s.contains(['\\', '/']))
        {
            t.add("why", why);
        }
        if let Some(n) = job.asked_gb {
            t.add("asked_gb", n);
        }
        if let Some(n) = job.place {
            t.add("place", n);
        }
        if let Some(gb) = job.ram_gb {
            t.add("ram_gb", gb);
        }
        if let Some(tid) = job.chat.and_then(|c| c.id).filter(|s| valid_id(s)) {
            t.add("chat", tid);
        }
    }
    for q in reply.quiet {
        let owner = q
            .project
            .as_deref()
            .filter(|s| safe(s))
            .map(project)
            .unwrap_or_else(|| "projects".into());
        let t = b.thing(
            format!("booking:{}:{}", q.start, q.end),
            &owner,
            "booking",
            "Quiet time",
            "booked",
        );
        t.add("start", q.start);
        t.add("end", q.end);
    }
    let pc = reply.pc;
    for (key, num) in [
        ("cpu_pct", pc.cpu_pct),
        ("ram_total_gb", pc.ram_total_gb),
        ("ram_free_gb", pc.ram_free_gb),
        ("gpu_util_pct", pc.gpu_util_pct),
        ("vram_total_gb", pc.vram_total_gb),
        ("vram_used_gb", pc.vram_used_gb),
    ] {
        if let Some(n) = num {
            b.fact("pc", key, n)
        } else {
            b.unknown("pc", key, "Provider has no reading")
        }
    }
    Ok(())
}

pub(super) fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 512
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.:%".contains(&c))
}

pub(super) fn db_files(p: &Path) -> [PathBuf; 3] {
    [
        p.to_owned(),
        PathBuf::from(format!("{}-wal", p.display())),
        PathBuf::from(format!("{}-journal", p.display())),
    ]
}

pub(super) fn value(row: &[Option<String>], i: usize) -> Read<&str> {
    row.get(i)
        .and_then(Option::as_deref)
        .ok_or_else(|| INVALID.into())
}

// Only report metadata under mapped roots. Never read the search index's text or summary.
// Prefixes are literal substrings, so '%' and '_' in a folder cannot widen the query.
fn reports(b: &mut Batch, path: &Path, home: &Path) -> Read<()> {
    let mut checks = Vec::new();
    let roots = [home.join("Projects")];
    for (i, root) in roots.iter().enumerate() {
        let prefix = format!("{}/", norm(root)).replace('\'', "''");
        checks.push(format!(
            "WHEN substr(p,1,length('{prefix}'))='{prefix}' THEN {i}"
        ));
    }
    let query = CString::new(format!(
        "WITH scoped AS (
        SELECT id,path,private,lower(replace(path,'\\','/')) AS p FROM files
        WHERE missing_since IS NULL OR missing_since=''
      ), located AS (
        SELECT id,path,private,CASE {} END AS root FROM scoped
      )
      SELECT 'scan',json_extract(value,'$.at'),NULL,NULL FROM meta WHERE name='last_scan'
      UNION ALL SELECT id,path,private,root FROM located WHERE root IS NOT NULL",
        checks.join(" ")
    ))
    .map_err(|_| INVALID)?;
    let rows = rocker::rows(path, &query)?;
    let mut it = rows.into_iter();
    let scan = it.next().ok_or("index scan time unavailable")?;
    if value(&scan, 0)? != "scan" {
        return Err("index scan time unavailable".into());
    }
    b.time = records::date(value(&scan, 1)?)?;
    for row in it {
        let path = value(&row, 1)?.replace('\\', "/");
        let Some(name) = path.rsplit('/').next() else {
            continue;
        };
        if !safe(name)
            || path
                .split('/')
                .any(|part| part == ".." || part.starts_with('.') || !safe(part))
            || rocker::picture(name)
        {
            continue;
        }
        let private = value(&row, 2)? != "0";
        let id = value(&row, 0)?.parse::<i64>().map_err(|_| INVALID)?;
        let root = value(&row, 3)?.parse::<usize>().map_err(|_| INVALID)?;
        let owner = match root {
            0 => {
                let prefix = roots[0].to_string_lossy().len() + 1;
                path.get(prefix..)
                    .and_then(|s| s.split_once('/'))
                    .map(|(p, _)| project(p))
                    .unwrap_or_else(|| "projects".into())
            }
            _ => return Err(INVALID.into()),
        };
        if !private {
            b.report_paths
                .insert(tree::path_key(&path), format!("report:{id}"));
        }
        b.path(format!("report:{id}"), path.clone());
        b.thing(
            format!("report:{id}"),
            &owner,
            "report",
            name,
            if private { "name only" } else { "indexed" },
        );
    }
    Ok(())
}

pub(super) fn read_chats(r: &mut Refresh, home: &Path, roots: &Roots, start: fn() -> Read<Option<i64>>) {
    let t3 = home.join(".t3/userdata/statev2.sqlite");
    if !t3.try_exists().unwrap_or(true)
        && !home.join(".t3/userdata/environment-id").try_exists().unwrap_or(true)
        && !remembered::any(home)
        && !r.old.get("t3").is_some_and(|entry| !entry.data.machine.is_empty()) {
        r.absent("t3", "T3 projects and chats");
        return;
    }
    let mut files = db_files(&t3).to_vec();
    files.push(home.join(".t3/userdata/environment-id"));
    files.push(t3::settings(home));
    let previous = r
        .old
        .get("t3")
        .map(|c| t3::History::from(&c.data))
        .unwrap_or_default();
    let label = "statev2.sqlite: projects, threads, runs, requests, senders, checkpoints";
    r.read("t3", label, 60, &files, |b| {
        t3::read(b, &t3, home, roots, start().unwrap_or(None), previous)
    });
}

pub(super) fn gather(
    r: &mut Refresh,
    home: &Path,
    tools: &Path,
    roots: &Roots,
    queue_bytes: fn(&Path) -> Read<Vec<u8>>,
    start: fn() -> Read<Option<i64>>,
    privacy: Option<&t3::Privacy>,
    space: fn(&mut Batch) -> Read<()>,
) {
    let mut queue_cache = r.take(&["jobs"]);
    let mut t3_cache = r.take(&["t3"]);
    let mut outside_cache = r.take(&["native", "codex", "claude"]);
    let refresh_chats = !r.current.contains_key("t3");
    let refresh_sessions = !r.current.contains_key("codex");
    let mut library_cache = r.take(&["library"]);
    let mut git_cache: [BTreeMap<String, Cached>; 2] = Default::default();
    for (i, id) in roots.keys().enumerate() {
        let k = format!("git:{id}");
        if let Some(c) = r.old.remove(&k) {
            git_cache[i % 2].insert(k, c);
        }
    }
    let at = r.at;
    // If one of them crashes, what the others and the last read found is still put back.
    let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| std::thread::scope(|scope| {
        std::thread::Builder::new().name("outside sessions".into()).spawn_scoped(scope, || {
            if !refresh_chats && !refresh_sessions {
                return;
            }
            let mut sessions = Refresh {
                old: &mut outside_cache,
                current: Default::default(),
                at,
            };
            outside::gather(&mut sessions, home, roots, refresh_sessions, privacy);
            sessions.done();
        }).expect("a thread");
        std::thread::Builder::new().name("job queue".into()).spawn_scoped(scope, || {
            let mut q = Refresh {
                old: &mut queue_cache,
                current: BTreeMap::new(),
                at,
            };
            let r = &mut q;
            let provider = tools.join("jobs.json");
            if !provider.try_exists().unwrap_or(true) || privacy.is_none() {
                r.absent("jobs", "Job queue");
                q.done();
                return;
            }
            r.read(
                "jobs",
                "Jobs snapshot",
                // Asked for once a minute at worst.
                90,
                std::slice::from_ref(&provider),
                |b| queue(b, &queue_bytes(&provider)?),
            );

            q.done();
        }).expect("a thread");
        std::thread::Builder::new().name("T3 database".into()).spawn_scoped(scope, || {
            if !refresh_chats {
                return;
            }
            let mut chats = Refresh {
                old: &mut t3_cache,
                current: BTreeMap::new(),
                at,
            };
            read_chats(&mut chats, home, roots, start);
            chats.done();
        }).expect("a thread");
        std::thread::Builder::new().name("library index".into()).spawn_scoped(scope, || {
            let mut index = Refresh {
                old: &mut library_cache,
                current: BTreeMap::new(),
                at,
            };
            let r = &mut index;
            let library = tools.join("library/library.db");
            if !library.try_exists().unwrap_or(true) || privacy.is_none() {
                r.absent("library", "Library index");
                index.done();
                return;
            }
            r.read(
                "library",
                "library.db: files, meta.last_scan",
                14400,
                &db_files(&library),
                |b| reports(b, &library, home),
            );

            index.done();
        }).expect("a thread");
        for (lane, cache) in git_cache.iter_mut().enumerate() {
            std::thread::Builder::new().name(format!("git history {lane}")).spawn_scoped(scope, move || {
                let mut git = Refresh {
                    old: cache,
                    current: BTreeMap::new(),
                    at,
                };
                records::commits(&mut git, roots, lane);
                git.done();
            }).expect("a thread");
        }
        records::gather(r, home, tools, tools, roots, privacy);
    })));
    for mut map in [t3_cache, queue_cache, library_cache, outside_cache]
        .into_iter()
        .chain(git_cache)
    {
        r.current.append(&mut map);
    }
    if let Err(crash) = ended { std::panic::resume_unwind(crash) }
    r.read("space", "Windows C: free bytes", 300, &[], space);
    // Follow T3's explicit local workspaces, including those outside Projects.
    // Never follow a network share, a private root or an inferred location.
    let mut external = Roots::new();
    let mapped: HashSet<_> = roots.values().map(|p| norm(p)).collect();
    for (folder, ids) in &r.current["t3"].data.workspaces {
        if mapped.contains(folder)
            || !folders::local(Path::new(folder))
            || privacy.is_none_or(|p| p.private_path(home, folder))
        {
            continue;
        }
        #[cfg(test)]
        if !folder.starts_with(&format!("{}/", norm(home))) {
            continue;
        }
        for id in ids {
            external.insert(id.clone(), PathBuf::from(folder));
        }
    }
    for lane in 0..2 {
        records::commits(r, &external, lane);
    }
    let names = home.join("AppData/Local/Rocker/search-names.bin");
    if !names.try_exists().unwrap_or(true) { return }
    r.record(
        "rocker",
        "Rocker/search-names.bin saved snapshot",
        0,
        &names,
        rocker::names,
    );
}
