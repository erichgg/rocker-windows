//! Open findings from a local system report. The settings name the text file. The Alerts button is available when it can be read.

use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Findings {
    /// "Checked at 05:01."
    pub checked: String,
    pub open: Vec<Finding>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Finding {
    /// Short enough for one line.
    pub text: String,
    pub whole: String,
    /// "Since 25 Dec, 23:27", "Since 25 Dec", or nothing.
    pub since: String,
    /// Which of its checks found it.
    pub about: String,
    /// The folder or file it's about.
    pub folder: Option<String>,
}

/// None when there's no such file.
pub fn read(file: &Path) -> Option<Findings> {
    std::fs::read_to_string(file).ok().map(|text| parse(&text))
}

fn parse(text: &str) -> Findings {
    let mut all = Findings::default();
    let mut open = false;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Updated ") {
            // The report starts this line with the date and time.
            let time = rest.split(['.', ' ']).nth(1).unwrap_or_default();
            all.checked = format!("Checked at {time}.");
        } else if line.starts_with("## ") {
            open = line.to_lowercase().contains("attention");
        } else if let Some(one) = line.strip_prefix("- ").filter(|_| open) {
            all.open.push(finding(one));
        }
    }
    all
}

/// The first sentence is what's wrong. The rest, such as how to fix it, is beside the list.
fn first(text: &str) -> &str {
    text.split_once(". ").map_or(text, |(first, _)| first)
}

fn finding(line: &str) -> Finding {
    let (tag, rest) = line.strip_prefix('[').and_then(|l| l.split_once("] ")).unwrap_or(("", line));
    // "(first seen 28 Dec 00:53)" today, "(first seen 25 Dec, 2 d ago)" later, and sometimes a note after it.
    let (whole, since) = match rest.rsplit_once(" (first seen ").and_then(|(text, when)| Some((text, when.split_once(')')?))) {
        Some((text, (when, note))) => {
            let day = when.split(',').next().unwrap_or(when);
            let since = match day.rsplit_once(' ') {
                Some((day, time)) if time.contains(':') => format!("Since {day}, {time}"),
                _ => format!("Since {day}"),
            };
            (format!("{text}{note}"), since)
        }
        None => (rest.to_string(), String::new()),
    };
    // The first sentence is what's wrong. The rest, such as how to fix it, is beside the list.
    // It starts with a folder more often than not, and the end of its path is the part worth reading.
    // A folder's name can have spaces, so it goes on until it says what the folder did.
    let path = whole.split_once(" grew ").map(|(p, _)| p).or(whole.split(' ').next()).filter(|p| p.as_bytes().get(1..3) == Some(b":\\"));
    let short = match path {
        Some(p) => format!("The {} folder{}", p.trim_end_matches('\\').rsplit('\\').next().unwrap_or(p), first(&whole[p.len()..])),
        None => first(&whole).split(';').next().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" "),
    };
    Finding { text: short.trim_end_matches('.').into(), since, about: check_name(tag), folder: path.map(String::from), whole }
}

fn maintenance_check(namespace: &str, cadence: &str) -> Option<&'static str> {
    // Decision: Keep the abbreviated namespace readable for existing reports.
    if !matches!(namespace, "maintenance" | "maint") {
        return None;
    }
    match cadence {
        "weekly" => Some("Weekly check"),
        "monthly" => Some("Monthly check"),
        _ => None,
    }
}

fn check_name(tag: &str) -> String {
    if tag.is_empty() {
        return "Health watch".into();
    }
    if let Some((namespace, cadence)) = tag.split_once('-')
        && let Some(name) = maintenance_check(namespace, cadence)
    {
        return name.into();
    }
    let words = tag.replace(['-', '_'], " ");
    let mut chars = words.chars();
    chars.next().into_iter().flat_map(char::to_uppercase).chain(chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_needs_attention_and_in_plain_words() {
        let page = "# System report\n\nUpdated 2030-03-12 08:15. Commit 40%, D: 120 GB free.\n\n## Needs attention\n\n\
            - [maintenance-weekly] D:\\Fixtures\\cache grew 3 GB (first seen 11 Mar 19:20)\n\
            - [maintenance-monthly] The inventory changed.\n\
            - [file-rules] Two files    differ; compare them. (first seen 12 Mar 08:10)\n\n## Resolved\n\n- An earlier issue: cleared\n";
        let f = parse(page);
        assert_eq!((f.checked.as_str(), f.open.len()), ("Checked at 08:15.", 3));
        let one = &f.open[0];
        assert_eq!(one.text, "The cache folder grew 3 GB");
        assert_eq!((one.since.as_str(), one.about.as_str()), ("Since 11 Mar, 19:20", "Weekly check"));
        assert_eq!(one.folder.as_deref(), Some("D:\\Fixtures\\cache"));
        assert_eq!((f.open[1].text.as_str(), f.open[1].about.as_str()), ("The inventory changed", "Monthly check"));
        assert_eq!((f.open[2].text.as_str(), f.open[2].about.as_str()), ("Two files differ", "File rules"));
        assert!(f.open[2].whole.ends_with("compare them."));
        assert_eq!(parse(""), Findings::default());
    }

    #[test]
    fn an_older_finding_says_its_day_and_keeps_its_instructions_out_of_the_list() {
        let old = finding("[maintenance-weekly] D:\\Fixtures\\cache grew 3 GB (1 GB to 4 GB). New in it: a 2 GB; b 1 GB. (first seen 25 Dec, 2 d ago)");
        assert_eq!((old.text.as_str(), old.since.as_str()), ("The cache folder grew 3 GB (1 GB to 4 GB)", "Since 25 Dec"));
        assert!(old.whole.ends_with("New in it: a 2 GB; b 1 GB."));
        let spaced = finding("[maintenance-weekly] D:\\Example Files\\Cache v1. 2 grew 3 GB since last week.");
        assert_eq!((spaced.folder.as_deref(), spaced.text.as_str()), (Some("D:\\Example Files\\Cache v1. 2"), "The Cache v1. 2 folder grew 3 GB since last week"));
        let noted = finding("[jobs] The weekly copy failed. (first seen 27 Dec, 1 d ago) Look at its log.");
        assert_eq!((noted.text.as_str(), noted.since.as_str()), ("The weekly copy failed", "Since 27 Dec"));
        assert_eq!(noted.whole, "The weekly copy failed. Look at its log.");
        let new = finding("[drift] New task: Backup. Check it, then accept it. (first seen 28 Dec 00:53)");
        assert_eq!((new.text.as_str(), new.since.as_str()), ("New task: Backup", "Since 28 Dec, 00:53"));
    }

    #[test]
    fn legacy_namespace_keeps_maintenance_labels() {
        assert_eq!(maintenance_check("maint", "weekly"), Some("Weekly check"));
        assert_eq!(maintenance_check("maint", "monthly"), Some("Monthly check"));
    }

    #[test]
    fn other_tags_are_humanized_without_splitting_utf8() {
        for (line, expected) in [
            ("[service-weekly] Check logs", "Service weekly"),
            ("[maintenance-quarterly] Check logs", "Maintenance quarterly"),
            ("[maintenance-monthly-extra] Check logs", "Maintenance monthly extra"),
            ("[maintenance_weekly] Check logs", "Maintenance weekly"),
            ("[über_prüfung] Check logs", "Über prüfung"),
            ("[ß_status] Check logs", "SS status"),
            ("[更新_確認] Check logs", "更新 確認"),
            ("[broken-tag Check logs", "Health watch"),
            ("[] Check logs", "Health watch"),
        ] {
            assert_eq!(finding(line).about, expected, "{line}");
        }
    }
}
