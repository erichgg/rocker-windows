//! Add a dated plan to the local list. File access runs on the reader thread.
use super::list::{self, List};
use chrono::{NaiveDate, NaiveTime, Utc};
use serde_json::{Value, json};
use std::{fs, io::{ErrorKind, Write}, path::Path};

const DAMAGED: &str = "Can’t add to this file. Check roadmap.json in About this list.";
const WRITE: &str = "Couldn’t save the plan. Check the folder permissions and free space.";
const CHANGED: &str = "The list changed. Check it before saving again.";

pub struct Draft {
    pub day: NaiveDate,
    time: Option<String>,
    title: String,
    project: String,
}

impl Draft {
    pub fn new(title: &str, date: &str, time: &str, project: &str) -> Result<Self, &'static str> {
        let title = title.trim();
        if title.is_empty() { return Err("Enter a title.") }
        let date = date.trim();
        let day = date.parse::<NaiveDate>().ok().filter(|d| d.to_string() == date && date.len() == 10)
            .ok_or("Enter a valid date in YYYY-MM-DD format.")?;
        let time = match time.trim() {
            "" => None,
            t => Some(NaiveTime::parse_from_str(t, "%H:%M").map_err(|_| "Use 24-hour time, for example 14:30.")?.format("%H:%M").to_string()),
        };
        let project = match project.trim() { "" => "Personal", p => p };
        Ok(Self { day, time, title: title.into(), project: project.into() })
    }
}

fn existing(path: &Path) -> Result<Option<Vec<u8>>, &'static str> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Ok(m) if m.is_file() && m.len() <= list::MOST => fs::read(path).map(Some).map_err(|_| WRITE),
        _ => Err(DAMAGED),
    }
}

/// Keep source metadata, optional fields and original owner names intact.
pub fn save(path: &Path, draft: &Draft, first: bool) -> Result<List, &'static str> {
    let original = existing(path)?;
    if original.is_none() && !first { return Err(CHANGED) }
    let mut doc: Value = if let Some(bytes) = &original {
        if list::parse(bytes).map_err(|_| DAMAGED)?.unread != 0 { return Err(DAMAGED) }
        let doc: Value = serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)).map_err(|_| DAMAGED)?;
        if doc["format"] != 1 || doc["sample"] == true { return Err(DAMAGED) }
        doc
    } else {
        json!({"format": 1, "items": [], "sources": {}, "projects": []})
    };
    let items = doc["items"].as_array_mut().ok_or(DAMAGED)?;
    let mut n = items.len() + 1;
    while items.iter().any(|item| item["id"] == format!("local:{n}")) { n += 1 }
    items.push(json!({
        "id": format!("local:{n}"), "source": "local", "title": draft.title,
        "project": draft.project, "owner": list::YOU, "with": list::YOU,
        "starts": "somebody", "state": "planned", "private": false,
        "due": {"day": draft.day.to_string(), "time": draft.time}
    }));
    let count = items.iter().filter(|i| i["source"] == "local").count();
    let local = &mut doc["sources"]["local"];
    local["name"] = json!("Local plans");
    local["read"] = json!(true);
    local["last_read"] = json!(Utc::now().to_rfc3339());
    local["items"] = json!(count);
    let projects = doc.as_object_mut().ok_or(DAMAGED)?.entry("projects").or_insert(json!([])).as_array_mut().ok_or(DAMAGED)?;
    if !projects.iter().any(|p| p["name"] == draft.project.as_str()) {
        projects.push(json!({"name": draft.project}));
    }
    let bytes = serde_json::to_vec_pretty(&doc).map_err(|_| WRITE)?;
    if bytes.len() as u64 > list::MOST { return Err("This list is full.") }
    let result = list::parse(&bytes).map_err(|_| DAMAGED)?;
    if result.unread > 0 { return Err(DAMAGED) }

    // Never truncate a good list. A new sibling file is complete before the swap.
    fs::create_dir_all(path.parent().ok_or(WRITE)?).map_err(|_| WRITE)?;
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&temp).map_err(|_| WRITE)?;
    let saved = (|| {
        file.write_all(&bytes).and_then(|_| file.sync_all()).map_err(|_| WRITE)?;
        drop(file);
        if existing(path)? != original { return Err(CHANGED) }
        fs::rename(&temp, path).map_err(|_| WRITE)
    })();
    if saved.is_err() { let _ = fs::remove_file(&temp); }
    saved.map(|_| result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_input_stays_in_the_form() {
        for (title, date, time) in [("   ", "2027-01-05", ""), ("Plan", "2027-02-29", ""), ("Plan", "2027-01-05", "25:00")] {
            assert!(Draft::new(title, date, time, "").is_err());
        }
    }

    #[test]
    fn local_round_trip_and_protection_against_lost_updates() {
        let dir = std::env::temp_dir().join(format!("roadmap-new-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("roadmap.json");
        let first = Draft::new("  Draw a map  ", "2027-01-05", "14:30", "Harbor").unwrap();
        let next = Draft::new("Review", "2027-01-06", "", "").unwrap();
        assert_eq!(save(&path, &next, false), Err(CHANGED));
        let list = save(&path, &first, true).unwrap();
        assert_eq!(list.items[0].title, "Draw a map");
        assert!(list.items[0].mine());
        assert_eq!(list.items[0].due.as_ref().unwrap().time, NaiveTime::from_hms_opt(14, 30, 0));
        let list = save(&path, &next, false).unwrap();
        assert_eq!(list, list::read(&path).unwrap());
        assert_eq!(list.items.len(), 2);
        assert_ne!(list.items[0].id, list.items[1].id);
        assert_eq!(list.items[1].project, "Personal");
        assert_eq!(list.items[1].due.as_ref().unwrap().time, None);
        assert_eq!(list.sources["local"].items, 2);
        for bytes in [b"{".as_slice(), br#"{"format":2}"#, br#"{"format":1,"sources":{},"items":[{}]}"#, include_bytes!("sample.json")] {
            fs::write(&path, bytes).unwrap();
            assert_eq!(save(&path, &next, false), Err(DAMAGED));
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
