//! Local presentation only. A link never changes a node's ID, path, parent or actions.
use crate::tree::{Tree, What, Words};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, LazyLock};

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Catalog {
    projects: Vec<Project>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Project {
    folder: String,
    name: Option<String>,
    parent: Option<String>,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    laptop: Vec<String>,
}

#[derive(PartialEq, Eq)]
pub struct Link {
    title: String,
    pub caption: String,
    pub search: String,
    // Only a local project that was explicitly listed can lend artwork.
    matches: Vec<String>,
    borrowed: Option<Arc<str>>,
}

#[cfg(test)]
pub(crate) fn sample_link() -> Arc<Link> {
    Arc::new(Link {
        title: "Orchard".into(),
        caption: "Copper Studio".into(),
        search: "night-garden Orchard Summer Wind Copper Studio".into(),
        matches: vec![],
        borrowed: None,
    })
}

impl Words {
    pub fn searchable(&self) -> &str {
        self.link.as_ref().map_or(&self.name, |l| &l.search)
    }
    pub fn title(&self) -> &str {
        self.link.as_ref().map_or(&self.name, |l| &l.title)
    }
    pub fn artwork(&self) -> Option<&Arc<str>> {
        self.logo
            .as_ref()
            .or_else(|| self.link.as_ref()?.borrowed.as_ref())
    }
}

fn label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 160
        && s == s.trim()
        && s != "."
        && s != ".."
        && !s.contains(['\\', '/', ':'])
        && !s.chars().any(char::is_control)
}

fn read() -> Option<(Catalog, u64)> {
    let path = crate::save::folder().join("project-links.json");
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || reparse(&meta) || meta.len() > 65536 {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let catalog: Catalog =
        serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).ok()?;
    let mut seen = std::collections::HashSet::new();
    for p in &catalog.projects {
        if !label(&p.folder)
            || !seen.insert(p.folder.to_lowercase())
            || !p
                .name
                .iter()
                .chain(&p.parent)
                .chain(&p.aliases)
                .chain(&p.laptop)
                .all(|v| label(v))
        {
            return None;
        }
    }
    Some((catalog, crate::save::sum(&bytes)))
}

// A restart picks up edits. The first-frame cache must use the very same revision.
static LINKS: LazyLock<(Catalog, u64)> = LazyLock::new(|| read().unwrap_or_default());
pub fn stamp() -> u64 {
    LINKS.1
}

fn reparse(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & 0x400 != 0
}

fn projects() -> Option<std::path::PathBuf> {
    let home = std::path::PathBuf::from(std::env::var_os("USERPROFILE")?);
    home.is_absolute().then(|| home.join("Projects"))
}

fn folder<'a>(base: &Path, path: &'a str) -> Option<&'a str> {
    let path = Path::new(path);
    let parent = path.parent()?.to_str()?.replace('\\', "/");
    if !parent.eq_ignore_ascii_case(&base.to_str()?.replace('\\', "/")) {
        return None;
    }
    path.file_name()?.to_str().filter(|s| label(s))
}

// Only the already discovered image inside this exact project. Reject junctions,
// traversal and alternate streams before opening any component outside the root.
fn approved(base: &Path, root: &str, file: &Arc<str>) -> Option<Arc<str>> {
    if reparse(&std::fs::symlink_metadata(base).ok()?) {
        return None;
    }
    let root = base.join(folder(base, root)?);
    let relative = Path::new(&**file).strip_prefix(&root).ok()?;
    let ext = relative.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "png" | "ico" | "jpg" | "jpeg" | "webp") {
        return None;
    }
    let mut here = base.to_owned();
    for part in std::iter::once(root.file_name()?).chain(relative.iter()) {
        let component = part.to_str()?;
        if !label(component) || component.ends_with('.') {
            return None;
        }
        here.push(part);
        if reparse(&std::fs::symlink_metadata(&here).ok()?) {
            return None;
        }
    }
    if !here.is_file() || crate::load::private(file) {
        return None;
    }
    Some(file.clone())
}

pub fn local(t: &mut Tree) {
    if let Some(base) = projects() {
        apply(t, &base, &LINKS.0)
    }
}

fn apply(t: &mut Tree, base: &Path, config: &Catalog) {
    let rules: HashMap<_, _> = config
        .projects
        .iter()
        .map(|p| (p.folder.to_lowercase(), p))
        .collect();
    let mut names = HashMap::new();
    let mut rows = vec![];
    for (i, n) in t.nodes.iter().enumerate() {
        if n.what != What::Project || n.gone || !crate::depth::allowed(t, i as u32) {
            continue;
        }
        let Some(root) = n.path.as_deref().and_then(|s| folder(base, s)) else {
            continue;
        };
        if !t
            .path_up(i as u32)
            .iter()
            .any(|&j| matches!(&*t.nodes[j as usize].id, "projects" | "tools"))
        {
            continue;
        }
        let key = root.to_lowercase();
        let rule = rules.get(&key).copied();
        let title = rule
            .and_then(|r| r.name.as_ref())
            .unwrap_or(&n.name)
            .clone();
        names.insert(key.clone(), title.clone());
        rows.push((i, root.to_owned(), key, title, rule));
    }
    for (i, root, key, title, rule) in rows {
        let n = &mut t.nodes[i];
        let mut caption = String::new();
        let mut labels = vec![root, title.clone(), n.name.clone()];
        let mut matches = vec![];
        if let Some(p) = rule {
            if let Some(parent) = &p.parent {
                let parent = parent.to_lowercase();
                if parent != key
                    && rules.contains_key(&parent)
                    && let Some(owner) = names.get(&parent)
                {
                    caption = owner.clone();
                }
            }
            labels.extend(p.aliases.clone());
            // Explicit laptop names replace automatic matching, including the folder name.
            let selected = if p.laptop.is_empty() {
                &labels
            } else {
                &p.laptop
            };
            matches.extend(selected.iter().map(|s| s.to_lowercase()));
        }
        labels.push(caption.clone());
        n.link = Some(Arc::new(Link {
            title,
            caption,
            search: labels.join(" "),
            matches,
            borrowed: None,
        }));
    }
}

pub fn laptop(t: &mut Tree) {
    let Some(base) = projects() else { return };
    let Some(area) = t.find(crate::tree::key("laptop")) else {
        return;
    };
    if t.nodes[area as usize].kids.is_empty() {
        return;
    }
    lend(t, &base, area);
}

fn lend(t: &mut Tree, base: &Path, area: u32) {
    let mut sources: HashMap<String, Option<usize>> = HashMap::new();
    for (i, n) in t.nodes.iter().enumerate() {
        let Some(link) = &n.link else { continue };
        if !crate::depth::allowed(t, i as u32) || n.gone {
            continue;
        }
        let (Some(path), Some(logo)) = (&n.path, &n.logo) else {
            continue;
        };
        if link.matches.is_empty() || approved(base, path, logo).is_none() {
            continue;
        }
        for name in &link.matches {
            let found = sources.entry(name.clone()).or_insert(Some(i));
            if *found != Some(i) {
                *found = None
            }
        }
    }
    for j in t.nodes[area as usize].kids.clone() {
        let n = &t.nodes[j as usize];
        if n.what != What::Project
            || n.logo.is_some()
            || !crate::depth::allowed(t, j)
            || n.name.eq_ignore_ascii_case("No project")
        {
            continue;
        }
        let Some(&Some(i)) = sources.get(&n.name.to_lowercase()) else {
            continue;
        };
        let src = &t.nodes[i];
        let art = src.logo.clone();
        let link = src.link.as_ref().unwrap();
        let title = n.name.clone();
        let search = format!("{} {}", title, link.search);
        let caption = link.caption.clone();
        t.nodes[j as usize].link = Some(Arc::new(Link {
            title,
            caption,
            search,
            matches: vec![],
            borrowed: art,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        find::Finder,
        tree::{Kind, NONE},
    };

    fn add(t: &mut Tree, area: u32, name: &str, path: &Path) -> u32 {
        let id = t.add(
            area,
            &format!("catalog:root:{name}"),
            What::Project,
            Kind::Project,
            name.into(),
            120.,
        );
        t.nodes[id as usize].path = Some(path.to_str().unwrap().into());
        id
    }

    #[test]
    fn a_caption_does_not_merge_source_cards_or_redirect_a_search() {
        let base = Path::new("C:/fixture/Projects");
        let mut t = Tree::default();
        t.add(NONE, "pc", What::Pc, Kind::Pc, "PC".into(), 0.);
        let a = t.add(0, "projects", What::Area, Kind::Area, "Building".into(), 0.);
        let studio = add(&mut t, a, "Workshop", &base.join("workshop"));
        let game = add(&mut t, a, "original", &base.join("night-garden"));
        let second = add(&mut t, a, "Harbor", &base.join("harbor"));
        t.nodes[studio as usize].time = 1;
        t.nodes[second as usize].time = 50;
        let config: Catalog = serde_json::from_str(
            r#"{"projects":[
          {"folder":"workshop","name":"Copper Studio"},
          {"folder":"NIGHT-garden","parent":"workshop","name":"Orchard","aliases":["Summer Wind"]},
          {"folder":"harbor","parent":"workshop","aliases":["Workshop export"]}]}"#,
        )
        .unwrap();
        let before = t.nodes[game as usize].clone();
        apply(&mut t, base, &config);
        t.heat();
        let n = &t.nodes[game as usize];
        assert_eq!(
            (n.key, n.par, &n.path, &n.name),
            (before.key, before.par, &before.path, &before.name)
        );
        assert_eq!(n.title(), "Orchard");
        assert_eq!(n.link.as_ref().unwrap().caption, "Copper Studio");
        t.summaries = crate::depth::summaries(&t);
        let mut side = crate::sidebar::Sidebar::default();
        side.query = "night-garden copper".into();
        assert_eq!(side.projects(&t, a), [game]);
        side.query = "copper".into();
        assert_eq!(side.projects(&t, a).len(), 3);
        let finder = Finder::new(&t);
        for query in [
            "Orchard",
            "night-garden",
            "summer wind",
            "original",
            "orchard copper",
        ] {
            assert_eq!(finder.find(query), [game]);
        }
        let hits = finder.find("Copper Studio");
        assert_eq!(hits.first(), Some(&studio), "an exact title outranks newer children");
        assert_eq!(finder.find("Workshop"), [studio, second], "the original title outranks an export prefix");
        for id in [studio, game, second] {
            assert!(hits.contains(&id))
        }
        assert_eq!(t.nodes[a as usize].kids.len(), 3);
        let mut hidden = t.clone();
        hidden.nodes[studio as usize].hidden = true;
        apply(&mut hidden, base, &config);
        assert!(
            hidden.nodes[game as usize]
                .link
                .as_ref()
                .unwrap()
                .caption
                .is_empty()
        );
    }

    #[test]
    fn project_links_never_resolve_paths_from_labels() {
        let root = Path::new("C:/fixture/Projects");
        for bad in [
            "C:/fixture/Life/fern",
            "C:/other/Projects/fern",
            "C:/fixture/Projects/group/fern",
            "C:/fixture/Projects/../fern",
        ] {
            assert!(folder(root, bad).is_none());
        }
        for bad in [
            "../escape",
            "C:photo",
            "name\nmore",
            r"\\share\file",
            "..",
            "",
        ] {
            assert!(!label(bad))
        }
        assert!(
            serde_json::from_str::<Catalog>(
                r#"{"projects":[{"folder":"fern","logo":"client.png"}]}"#
            )
            .is_err()
        );
    }

    #[test]
    fn artwork_needs_one_visible_approved_source_and_stays_local() {
        use std::fs;
        let tmp = std::env::temp_dir().join(format!("map-link-{}", std::process::id()));
        fs::create_dir(&tmp).unwrap();
        let base = tmp.join("Projects");
        let root = base.join("fern");
        fs::create_dir_all(&root).unwrap();
        let logo = root.join("art.png");
        fs::write(&logo, b"fixture").unwrap();
        let mut t = Tree::default();
        t.add(NONE, "pc", What::Pc, Kind::Pc, "PC".into(), 0.);
        let a = t.add(0, "projects", What::Area, Kind::Area, "Building".into(), 0.);
        let laptop = t.add(0, "laptop", What::Area, Kind::Area, "Laptop".into(), 0.);
        let src = add(&mut t, a, "Fern", &root) as usize;
        t.nodes[src].logo = Some(logo.to_str().unwrap().into());
        let child = t.add(
            laptop,
            "laptop:sample:1",
            What::Project,
            Kind::Project,
            "Fern copy".into(),
            0.,
        ) as usize;
        let scratch = t.add(
            laptop,
            "laptop:sample:2",
            What::Project,
            Kind::Project,
            "No project".into(),
            0.,
        ) as usize;
        let config:Catalog=serde_json::from_str(r#"{"projects":[{"folder":"fern","laptop":["Fern copy","No project"]},{"folder":"elm","aliases":["Fern copy"]}]}"#).unwrap();
        let test = |mut t: Tree, ok| {
            apply(&mut t, &base, &config);
            lend(&mut t, &base, laptop);
            assert_eq!(t.nodes[child].artwork().is_some(), ok);
            assert!(t.nodes[scratch].artwork().is_none());
            assert!(t.nodes[child].logo.is_none() && t.nodes[child].path.is_none());
            assert_eq!(t.nodes[child].id.as_ref(), "laptop:sample:1");
        };
        test(t.clone(), true);
        let mut competing = t.clone();
        let alt = base.join("elm");
        let export = add(&mut competing, a, "Elm", &alt) as usize;
        test(competing.clone(), true); // An export with no artwork does not compete.
        fs::create_dir(&alt).unwrap();
        let second = alt.join("icon.png");
        fs::write(&second, b"synthetic").unwrap();
        competing.nodes[export].logo = Some(second.to_str().unwrap().into());
        test(competing, false);
        fs::remove_file(second).unwrap();
        fs::remove_dir(alt).unwrap();
        let mut wrong = t.clone();
        wrong.nodes[child].name = "Fern".into();
        test(wrong, false); // The explicit laptop list excludes this automatic match.
        let mut hidden = t.clone();
        hidden.nodes[src].hidden = true;
        test(hidden, false);
        let mut other = t.clone();
        other.nodes[src].path = Some(tmp.join("Life/fern").to_str().unwrap().into());
        test(other, false);
        let other = base.join("outside.png");
        fs::write(&other, b"fixture").unwrap();
        for image in [
            &other,
            &root.join("../outside.png"),
            &root.join("missing.png"),
        ] {
            t.nodes[src].logo = Some(image.to_str().unwrap().into());
            test(t.clone(), false);
        }
        fs::remove_file(logo).unwrap();
        fs::remove_file(other).unwrap();
        for path in [&root, &base, &tmp] {
            fs::remove_dir(path).unwrap()
        }
    }
}

// Run only in the off-screen test harness, with a fresh synthetic home and fixture logos.
#[cfg(test)]
#[test]
#[ignore = "requires an isolated project fixture and the graphics adapter"]
fn project_card_pictures() {
    use crate::tree::key;
    use collect::{Fact, Map, Thing};
    let home = std::path::PathBuf::from(std::env::var_os("USERPROFILE").unwrap());
    assert!(
        home.file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("map-short-parts-")
    );
    assert_eq!(crate::save::folder(), home.join("local/Rocker Map"));
    let out = home.join("sample");
    std::fs::create_dir(&out).unwrap();
    let time = crate::load::now();
    let row = |id: &str, parent: &str, kind, name: &str| Thing {
        id: id.into(),
        parent: (!parent.is_empty()).then(|| parent.into()),
        kind,
        name: name.into(),
        state: "unknown",
        proof: "fixture",
        source: "fixture".into(),
        time,
        facts: vec![],
    };
    let mut things = vec![
        row("pc", "", "pc", "This PC"),
        row("projects", "pc", "area", "Building"),
        row("laptop", "pc", "area", "Laptop"),
    ];
    let mut paths = HashMap::new();
    for (k, (folder, title)) in [
        ("studio", "Copper Studio"),
        ("bench", "Workbench"),
        ("kites", "Breeze"),
        ("night-garden", "night-garden"),
        ("orchard", "orchard"),
        ("charts", "charts"),
        ("field", "Field Notes"),
        ("park", "Parked"),
        ("tides", "Tides"),
    ]
    .into_iter()
    .enumerate()
    {
        let path = home.join("Projects").join(folder);
        let root = format!("root:{folder}");
        let id = if k < 3 {
            format!("t3:demo:{folder}")
        } else {
            format!("catalog:{root}")
        };
        things.push(row(&root, "projects", "folder", folder));
        paths.insert(root.clone(), path.to_string_lossy().into_owned());
        if k < 3 {
            paths.insert(
                format!("logo:{id}"),
                path.join("icon.png").to_string_lossy().into_owned(),
            );
            paths.insert(id.clone(), path.to_string_lossy().into_owned());
            things.push(row(&format!("chat:demo:{k}"), &id, "chat", "Check sample"));
        }
        let mut p = row(
            &id,
            "projects",
            if k < 3 { "project" } else { "catalog_project" },
            title,
        );
        p.facts.push(Fact {
            key: "folder".into(),
            value: root.into(),
            source: "fixture".into(),
            time,
            reason: None,
        });
        things.push(p);
    }
    let map = Map {
        version: 2,
        time,
        privacy_digest: None,
        sources: Default::default(),
        things: things.into(),
        paths: paths.into(),
        links: Default::default(),
        counts: Default::default(),
        homes: Default::default(),
    };
    let tree = crate::load::grow(&map, &mut Default::default());
    let checked = |t: &Tree| {
        let finder = crate::find::Finder::new(t);
        for (folder, title, caption) in [
            ("night-garden", "Garden Puzzle", "Copper Studio"),
            ("orchard", "Orchard", "Copper Studio"),
            ("charts", "Atlas", "Workbench"),
        ] {
            let i = t.find(key(&format!("catalog:root:{folder}"))).unwrap();
            let n = &t.nodes[i as usize];
            assert_eq!(n.title(), title);
            assert_eq!(n.link.as_ref().unwrap().caption, caption);
            assert!(
                finder.find(title).contains(&i)
                    && finder.find(folder).contains(&i)
                    && finder.find(caption).contains(&i)
            );
            assert_eq!(
                crate::open::place(n),
                Some(home.join("Projects").join(folder))
            );
        }
        let l = t.find(key("laptop")).unwrap();
        let kids = &t.nodes[l as usize].kids;
        assert_eq!(kids.len(), 4);
        for &i in kids {
            let n = &t.nodes[i as usize];
            assert_eq!(n.artwork().is_some(), n.name != "No project");
            assert!(n.path.is_none() && n.logo.is_none());
        }
    };
    checked(&tree);
    let data = crate::save::packed(&tree, time, crate::save::privacy()).unwrap();
    assert!(!data.windows(13).any(|b| b == b"Garden Puzzle"));
    let file = crate::save::folder().join("last.map");
    assert!(!file.exists());
    std::fs::write(file, data).unwrap();
    checked(&crate::save::last().unwrap().0);
    let path = |s: &str| out.join(s).to_string_lossy().into_owned();
    crate::quiet::run(&[
        path("laptop.png"),
        "home".into(),
        format!("save={}", path("main.png")),
        "find=night-garden".into(),
        format!("save={}", path("search.png")),
        "esc".into(),
        "laptop".into(),
        "home".into(),
    ]);
}
