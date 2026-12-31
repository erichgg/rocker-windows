//! Read only the chosen local trees. The catalogue and search text live in memory.
use super::{covers, data::{self, Books, Piece}, page};
use std::collections::{HashMap, HashSet};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, UNIX_EPOCH};

const DOCUMENT: u64 = 900_000;
const TEXT: usize = 64 << 20;
const ENTRIES: usize = 200_000;
const FILES: usize = 15_000;
const IMAGE: u64 = 12 << 20;
const UNSAFE: u32 = 0x2 | 0x4 | 0x400 | 0x1000 | 0x40000 | 0x400000;
static GENERATION: AtomicU64 = AtomicU64::new(1);
pub fn generation() -> u64 { GENERATION.load(Ordering::Acquire) }
pub fn invalidate() { GENERATION.fetch_add(1, Ordering::AcqRel); }

#[derive(Default)]
pub struct Local {
    text: Vec<String>,
    pub images: HashSet<PathBuf>,
    pub roots: Vec<PathBuf>,
    pub policy: String,
    pub missed: usize,
    pub limited: bool,
}
impl Local {
    pub fn current(&self) -> bool {
        collect::privacy().as_ref()==Some(&self.policy) &&
            collect::folders().is_ok_and(|roots|roots==self.roots)
    }
    pub fn matches(&self, words: &[String]) -> Vec<u32> {
        self.text.iter().enumerate().filter_map(|(i,text)| {
            words.iter().all(|w| text.contains(w.as_str())).then_some(i as u32)
        }).collect()
    }
    pub fn status(&self) -> String {
        if self.limited { return "Scan limit reached. Choose a smaller folder.".into() }
        if self.missed != 0 { return format!("{} skipped. Check access, size, or file format.", self.missed) }
        if self.roots.is_empty() { return "No folders selected".into() }
        format!("{} scanned", super::many(self.roots.len() as i64,"folder","folders"))
    }
}

fn sensitive(name: &str) -> bool {
    let low = name.to_lowercase();
    let condensed: String = low.chars().filter(|c| c.is_alphanumeric()).collect();
    low.starts_with('.') || low.split(|c: char| !c.is_alphanumeric()).any(|w| matches!(w,
        "key" | "keys" | "auth" | "token" | "tokens" | "private" | "secret" | "secrets" |
        "passwd" | "passphrase" | "credentials" | "credential" | "seed" | "wallet" | "pem" |
        "pfx" | "keystore" | "cookies" | "password" | "passwords" | "pwd" | "vault"))
        || ["password","apikey","accesskey","privatekey","recoverycode","recoveryphrase",
            "seedphrase","idrsa","ided25519","accesstoken","authtoken","clientsecret","backupcode"]
            .iter().any(|key| condensed.contains(*key))
}

fn risky(text: &str) -> bool {
    text.lines().any(|line| {
        let low = line.trim_start().to_ascii_lowercase();
        low.contains("private key-----") || low.contains("authorization: bearer ")
            || low.split_once(['=',':']).is_some_and(|(label, value)| {
                if value.trim().is_empty() || label.len()>100 {return false}
                let tag=label.replace(['_', '-', ' '], "");
                ["password","passwd","apikey","secret","accesstoken","authtoken","privatekey",
                 "recoveryphrase","seedphrase","accesskey","bearertoken","refreshtoken","credential"]
                .iter().any(|key| tag.contains(*key))
            })
    })
}

pub fn kind(path:&Path)->Option<usize> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "md" | "markdown" => Some(0), "txt" => Some(1), "html" | "htm" => Some(2), _ => None,
    }
}
pub const LABELS: [&str; 3] = ["Markdown", "Text", "Web page"];

// Saved HTML is text only. Never execute markup or resolve a resource.
fn html(raw: &str) -> String {
    let mut out = String::new();
    let low = raw.to_ascii_lowercase();
    let mut at = 0;
    while let Some(begin) = raw[at..].find('<').map(|i| at+i) {
        out.push_str(&raw[at..begin]);
        if low[begin..].starts_with("<!--") {
            let Some(end) = low[begin+4..].find("-->") else { return out };
            at=begin+4+end+3;
            continue
        }
        let Some(end) = raw[begin..].find('>').map(|i|begin+i) else {return out};
        let tag = low[begin+1..end].split_whitespace().next().unwrap_or("");
        at=end+1;
        if matches!(tag, "script"|"style"|"svg"|"template"|"noscript") {
            let Some(pos)=low[at..].find(&format!("</{tag}>")) else {return out};
            at+=pos+tag.len()+3;
        }
        if matches!(tag.trim_matches('/'), "p"|"br"|"title"|"h1"|"h2"|"li"|"div"|"tr"|"section"|"body") {
            out.push('\n');
        } else { out.push(' '); }
    }
    out.push_str(&raw[at..]);
    out.replace("&nbsp;", " ").replace("&quot;","\"").replace("&#39;","'").replace("&lt;","<")
        .replace("&gt;",">").replace("&amp;","&")
}

fn decode(path: &Path, bytes: &[u8]) -> Option<String> {
    if bytes.contains(&0) { return None }
    let raw = std::str::from_utf8(bytes).ok()?.trim_start_matches('\u{feff}');
    Some(if kind(path)?==2 { html(raw) } else { raw.to_owned() })
}

pub fn checked(path: &Path, sha: &str) -> Option<String> {
    if collect::private_path(path.to_str()?) {return None}
    let bytes = covers::bytes(path, DOCUMENT, Instant::now()+Duration::from_secs(3))?;
    if data::digest(&bytes)? != sha { return None }
    decode(path, &bytes)
}
pub fn image_hash(path:&Path) -> Option<String> {
    data::digest(&covers::bytes(path, IMAGE, Instant::now()+Duration::from_secs(2))?)
}

fn title(path:&Path, text:&str, k:usize)->String {
    let name=path.file_stem().and_then(|s|s.to_str()).unwrap_or("Untitled");
    let heading=match k {
        0=>text.lines().find_map(|l|l.trim().strip_prefix("# ")),
        2=>text.lines().map(str::trim).find(|s|!s.is_empty()),
        _=>None,
    };
    heading.map(str::trim).filter(|s|!s.is_empty()).unwrap_or(name).chars().take(200).collect()
}

fn allowed(root:&Path, path:&Path)->bool {
    path.strip_prefix(root).is_ok_and(|rest| rest.iter().all(|part|part.to_str().is_some_and(|s|!sensitive(s))))
}

fn pictures(private:&impl Fn(&str)->bool,path:&Path,text:&str,root:&Path,books:&mut Books, budget:&mut u64)->u32 {
    use pulldown_cmark::{Event, Parser, Tag};
    if !text.contains("](") && !text.contains("![") { return 0 }
    let mut count=0;
    for event in Parser::new(text) {
        let dest=match event {
            Event::Start(Tag::Image{dest_url,..}|Tag::Link{dest_url,..})=>dest_url,
            _=>continue,
        };
        let Some(pic)=page::local(path,&dest) else {continue};
        if !allowed(root,&pic) || pic.to_str().is_none_or(private) || !pic.extension().and_then(|s|s.to_str()).is_some_and(|s|crate::pictures::is(&s.to_ascii_lowercase())) { continue }
        if *budget==0 || count==32 {break}
        let Some(bytes)=covers::bytes(&pic,IMAGE.min(*budget),Instant::now()+Duration::from_secs(2)) else { continue };
        *budget-=bytes.len() as u64;
        if let Some(hash)=data::digest(&bytes) {
            books.pictures.insert(hash);
            books.local.as_mut().unwrap().images.insert(pic);
            count+=1;
        }
    }
    count
}

pub fn read(roots:Vec<PathBuf>, now:i64, epoch:u64)->Result<Books,String> {
    let policy=collect::privacy().ok_or_else(||"Privacy settings couldn’t be checked. Refresh after restoring them.".to_owned())?;
    if collect::folders().is_err() {return Err("Couldn’t read the folder list. Check the folders in Map.".into())}
    let private=collect::path_filter();
    gather(roots,now,epoch,policy,private)
}
fn gather(roots:Vec<PathBuf>,now:i64,epoch:u64,policy:String,private:impl Fn(&str)->bool)->Result<Books,String> {
    let mut books=Books{ made:now, subjects:vec![String::new()], local:Some(Local{roots:roots.clone(),policy,..Default::default()}), ..Default::default() };
    let mut seen=HashSet::new();
    let mut groups=HashMap::new();
    let mut size=0;
    let mut entries=0;
    let mut image_budget=96u64<<20;
    let mut missed=0;
    let mut limited=false;
    let mut docs=Vec::new();
    'roots: for root in roots {
        if root.to_str().is_none_or(&private) { missed+=1; continue }
        if root.file_name().and_then(|s|s.to_str()).is_none_or(sensitive)
            || covers::local_path(&root,Instant::now()+Duration::from_secs(2)).is_none()
            || !std::fs::symlink_metadata(&root).is_ok_and(|m|m.is_dir() && m.file_attributes() & UNSAFE==0) {
            missed+=1;
            continue
        }
        let mut stack=vec![(root.clone(),0)];
        while let Some((dir,depth))=stack.pop() {
            if depth>48 { limited=true; continue }
            if generation()!=epoch {return Err("superseded".into())}
            if !seen.insert(dir.to_string_lossy().to_lowercase()) {continue}
            if covers::local_path(&dir,Instant::now()+Duration::from_secs(2)).is_none(){missed+=1;continue}
            let Ok(items)=std::fs::read_dir(&dir) else {missed+=1;continue};
            for item in items {
                if generation()!=epoch {return Err("superseded".into())}
                entries+=1;
                if entries>ENTRIES || docs.len()>=FILES || size>=TEXT { limited=true;break 'roots }
                let Ok(item)=item else {missed+=1;continue};
                let Some(name)=item.file_name().to_str().map(str::to_owned) else {missed+=1;continue};
                if sensitive(&name) {continue}
                let Ok(meta)=item.metadata() else {missed+=1;continue};
                if meta.file_attributes() & UNSAFE!=0 { continue }
                let path=item.path();
                if path.to_str().is_none_or(&private) {continue}
                if meta.is_dir() {
                    if !matches!(name.to_ascii_lowercase().as_str(),"node_modules"|"target"|"__pycache__"|"appdata"|"$recycle.bin"|"system volume information") {
                        stack.push((path,depth+1))
                    }
                    continue
                }
                let Some(k)=kind(&path) else {continue};
                if !meta.is_file() || meta.len()>DOCUMENT || meta.len()==0 {missed+=1;continue}
                let Some(bytes)=covers::bytes(&path,DOCUMENT,Instant::now()+Duration::from_secs(3)) else {missed+=1;continue};
                let Some(text)=decode(&path,&bytes) else {missed+=1;continue};
                if text.trim().is_empty() || risky(&text) { continue }
                let Some(sha)=data::digest(&bytes) else {missed+=1;continue};
                let Some(full)=path.to_str() else {missed+=1;continue};
                let folder=dir.strip_prefix(root.parent().unwrap_or(&root)).unwrap_or(&dir).to_string_lossy().replace('\\',"/");
                let project=*groups.entry(dir.clone()).or_insert_with(||{
                    books.projects.push(folder.clone());
                    (books.projects.len()-1) as u32
                });
                let changed=meta.modified().ok().and_then(|t|t.duration_since(UNIX_EPOCH).ok()).map_or(0,|d|d.as_secs() as i64);
                let title=title(&path,&text,k);
                let search=format!("{title}\n{name}\n{folder}\n{}\n{text}",LABELS[k]).to_lowercase();
                size+=search.len();
                let pictures=if k==0 {pictures(&private,&path,&text,&root,&mut books,&mut image_budget)} else {0};
                let Some(hash)=data::digest(full.as_bytes()) else {missed+=1;continue};
                let id=i64::from_str_radix(&hash[..15],16).unwrap();
                let q=Piece{id,kind:k,title,project,changed,month:data::month(changed),path:full.replace('\\',"/"),sha,
                    pictures,words:text.split_whitespace().count() as u32,..Default::default()};
                docs.push((q,search));
            }
        }
    }
    docs.sort_unstable_by(|(a,_),(b,_)|b.date().cmp(&a.date()).then_with(||a.path.cmp(&b.path)));
    let local=books.local.as_mut().unwrap();
    local.missed=missed;
    local.limited=limited;
    for (q,text) in docs {
        books.at.insert(q.id,books.pieces.len() as u32);
        books.pieces.push(q);
        local.text.push(text);
    }
    books.shelved=[books.pieces.len() as i64,books.pieces.len() as i64,0,0,0];
    Ok(books)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_search_skips_scripts_styles_and_secret_material() {
        let page = html("<TITLE>Garden &amp; trees</TITLE><script>hidden()</script><STYLE>ignored</STYLE><p>Pruning</p>");
        assert!(page.contains("Garden & trees") && page.contains("Pruning"));
        assert!(!page.contains("hidden") && !page.contains("ignored"));
        for name in ["secrets", "passwords.txt", "api-key.md", ".env.txt", "id_rsa.md", "Recovery Codes.txt"] {
            assert!(sensitive(name), "{name}");
        }
        assert!(!sensitive("Keyboard shortcuts.txt"));
        assert!(risky("api_key = example"));
        assert!(risky("-----BEGIN PRIVATE KEY-----"));
        assert!(!risky("How to change a password"));
        assert!(decode(Path::new("test.txt"), b"binary\0data").is_none());
    }

    #[test]
    fn selected_folder_search_refresh_and_exclusions() {
        use std::fs;
        let root = std::env::temp_dir().join(format!("rocker-reading-{}-{}",
            std::process::id(), std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&root).unwrap();
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
        let _fixture = Fixture(root.clone());
        // Windows can return a short alias for TEMP. Use the same full
        // local paths as the folder picker, including for handle checks.
        let full = root.canonicalize().unwrap();
        let root = PathBuf::from(full.to_str().unwrap().trim_start_matches(r"\\?\"));
        let folder = root.join("Garden");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("index.md"), "# Red maple\nWater after replanting.").unwrap();
        fs::write(folder.join("notes.txt"), "Daffodils in spring").unwrap();
        fs::write(folder.join("index.htm"), "<title>Trees</title><p>Birch</p>").unwrap();
        fs::write(folder.join("passwords.txt"), "excluded").unwrap();
        fs::write(folder.join("plans.txt"), "password: example").unwrap();
        fs::write(folder.join("restricted.md"), "# Excluded").unwrap();
        fs::write(folder.join("example.pdf"), "excluded").unwrap();
        let scan = || gather(vec![root.clone(),folder.clone()], 1_700_000_000, generation(),
            String::new(), |path| path.ends_with("restricted.md")).unwrap();
        let end = Instant::now() + Duration::from_secs(3);
        assert!(covers::local_path(&root, end).is_some(), "fixture needs a local disk");
        let text = covers::bytes(&folder.join("index.md"), DOCUMENT, end).expect("read safe fixture");
        assert!(data::digest(&text).is_some(), "hash fixture");
        let books = scan();
        assert_eq!(books.pieces.len(), 3, "{}", books.local.as_ref().unwrap().status());
        let matches = |b:&Books, query:&str| b.local.as_ref().unwrap().matches(&super::super::find::asked(query));
        assert_eq!(matches(&books,"garden replanting").len(), 1);
        assert_eq!(matches(&books,"birch").len(), 1);
        assert!(matches(&books,"excluded").is_empty());
        assert!(books.pieces.iter().any(|q|q.title=="Red maple" && q.date()>0));
        fs::write(folder.join("notes.txt"), "Bluebells").unwrap();
        fs::remove_file(folder.join("index.md")).unwrap();
        let newer = scan();
        assert!(matches(&newer,"replanting").is_empty());
        assert!(matches(&newer,"daffodils").is_empty());
        assert_eq!(matches(&newer,"bluebells").len(),1);
    }
}
