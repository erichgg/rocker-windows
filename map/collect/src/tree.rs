//! A tree for zooming, with explicit secondary links for shared folders and provenance.
use super::*;

pub(super) fn path_key(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    records::norm(Path::new(s)).hash(&mut h);
    h.finish()
}

fn unlinked(t: &mut Thing, reason: &'static str) {
    t.parent = Some("unlinked".into());
    t.proof = reason;
}

pub(super) fn connect(
    parts: &BTreeMap<String, Cached>,
    things: &mut Vec<Arc<Thing>>,
    indices: &mut HashMap<u64, usize>,
    moved: &mut Moved,
) -> (Vec<Link>, HashMap<String, Vec<String>>) {
    let mut links = Vec::new();
    let mut owners: HashMap<String, Vec<String>> = HashMap::new();
    for item in things.iter().filter(|t| t.kind == "project") {
        if let Some(root) = item.fact("folder").and_then(|f| f.value.as_str()) {
            owners.entry(root.into()).or_default().push(item.id.clone());
        }
    }
    let mut catalog = Batch::at("catalog", parts["catalog"].source.time);
    for t in things.iter().filter(|t| t.id.starts_with("root:")) {
        if (t.fact("catalog_name").is_some() || t.fact("selected").is_some()) && !owners.contains_key(&t.id) {
            let id = format!("catalog:{}", t.id);
            let proj = catalog.thing(
                id.clone(),
                t.parent.as_deref().unwrap_or("unlinked"),
                "catalog_project",
                &t.name,
                "unknown",
            );
            if t.fact("selected").is_some() {
                proj.kind = "project";
                proj.source = "projects".into();
                proj.proof = "Selected folder";
            } else {
                proj.proof = "PROJECTS.md folder and directory entry";
            }
            proj.add("folder", t.id.clone());
            owners.insert(t.id.clone(), vec![id]);
        }
    }
    for item in catalog.things {
        indices.insert(number(&item.id), things.len());
        things.push(item);
    }
    for (root, projects) in &owners {
        let Some(&folder) = indices.get(&number(root)) else {
            continue;
        };
        for id in projects {
            let facts = things[folder].facts.clone();
            let proj = Arc::make_mut(&mut things[indices[&number(id)]]);
            links.push(Link {
                from: id.clone(),
                to: root.clone(),
                kind: "workspace",
                source: proj.source.clone(),
                time: proj.time,
                proof: proj.proof,
            });
            for f in facts {
                if f.key != "catalog_name" && proj.fact(&f.key).is_none() {
                    proj.facts.push(f);
                }
            }
        }
    }
    let mut had = std::mem::take(moved);
    for t in things.iter_mut() {
        let Some(parent) = t.parent.as_deref() else {
            continue;
        };
        if let Some(ids) = owners
            .get(parent)
            .filter(|_| matches!(t.kind, "find" | "report"))
        {
            if let [only] = ids.as_slice() {
                let raw = t.clone();
                match had.remove(&(Arc::as_ptr(t) as usize)) {
                    Some((_, made)) if made.parent.as_ref() == Some(only) => *t = made,
                    _ => {
                        let t = Arc::make_mut(t);
                        t.parent = Some(only.clone());
                        t.proof = match t.kind {
                            "report" => "files.path and sole project for folder",
                            _ => "finds.json project and sole project for folder",
                        };
                    }
                }
                moved.insert(Arc::as_ptr(&raw) as usize, (raw, t.clone()));
            } else {
                unlinked(Arc::make_mut(t), "More than one T3 project uses this folder");
            }
        } else if !indices.contains_key(&number(parent)) {
            unlinked(Arc::make_mut(t), "Parent record absent");
        }
    }
    // A corrupt helper relationship must never make the map loop.
    let mut done = HashSet::new();
    for i in 0..things.len() {
        if !matches!(things[i].kind, "chat" | "helper" | "archived_chat") || done.contains(&i) {
            continue;
        }
        let mut chain = HashSet::new();
        let mut at = i;
        while !done.contains(&at) {
            if !chain.insert(at) {
                unlinked(Arc::make_mut(&mut things[at]), "Loop in T3 lineage");
                break;
            }
            let Some(parent) = &things[at].parent else {
                break;
            };
            at = indices[&number(parent)];
        }
        done.extend(chain);
    }
    for c in parts.values() {
        links.extend(
            c.data
                .links
                .iter()
                .filter(|l| indices.contains_key(&number(&l.from)) && indices.contains_key(&number(&l.to)))
                .cloned(),
        );
    }
    for (find, key) in &parts["finds"].data.origins {
        if let Some(report) = parts["library"].data.report_paths.get(key) {
            links.push(Link {
                from: find.clone(),
                to: report.clone(),
                kind: "source report",
                source: "finds".into(),
                time: parts["finds"].source.time,
                proof: "finds.json from equals library.db files.path",
            });
        }
    }
    links.sort_by(|a, b| (&a.from, &a.to, a.kind).cmp(&(&b.from, &b.to, b.kind)));
    (links, owners)
}

/// Where a job or a booking goes, once everything else has its place. `known` says whether a row is on the map.
pub(super) fn place_job(
    t: &mut Thing,
    chats: &Cached,
    owners: &HashMap<String, Vec<String>>,
    known: impl Fn(&str) -> bool,
) {
    if t.kind == "job" {
        if let Some(f) = t.facts.iter_mut().find(|f| f.key == "chat") {
            let chat = format!("chat:{}:{}", chats.data.machine, f.value.as_str().unwrap_or(""));
            if chats.source.status == "unknown" || chats.data.private_chats.contains(&chat) {
                t.name = "Private job".into();
            }
            if known(&chat) {
                f.value = chat.clone().into();
                t.parent = Some(chat);
                t.proof = "ws jobs chat.id";
            } else {
                t.facts.retain(|f| f.key != "chat");
            }
        }
        if t.name == "Private job" {
            t.facts.retain(|f| f.key != "why");
        }
    }
    let Some(parent) = t.parent.as_deref() else {
        return;
    };
    if let Some(ids) = owners.get(parent) {
        if let [only] = ids.as_slice() {
            t.parent = Some(only.clone());
            t.proof = "ws jobs project and sole project for folder";
        } else {
            unlinked(t, "More than one T3 project uses this folder");
        }
    } else if !known(parent) || parent == "projects" {
        unlinked(t, "Parent record absent");
    }
}

pub(super) fn active<'a>(
    things: impl Iterator<Item = &'a Thing>,
    at: impl Fn(usize) -> &'a Thing,
    indices: &HashMap<u64, usize>,
    sources: &BTreeMap<String, Source>,
) -> HashMap<String, (String, i64)> {
    let mut result = HashMap::new();
    for t in things
        .filter(|t| t.state == "running" && sources[&t.source].status == "ok")
    {
        let mut node = t;
        while let Some(parent) = &node.parent {
            node = at(indices[&number(parent)]);
            if matches!(node.kind, "project" | "catalog_project") {
                result.insert(node.id.clone(), (t.source.clone(), t.time));
                break;
            }
        }
    }
    result
}
