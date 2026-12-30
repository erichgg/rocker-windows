//! A union inside one dimension, an intersection across dimensions.
//! Store ids, never names. Here::renew remaps them after a refresh.
use super::*;

pub(super) const ACTIVITY: i32 = 11;
pub(super) const SCOPE: i32 = 12;
pub(super) const RESET: i32 = 13;

pub(super) const KIND_WORDS: [&str; 7] = [
    "Reports",
    "Rules",
    "Memory notes",
    "Skills",
    "Tools",
    "Project pages",
    "Decisions",
];

#[derive(Clone, Default, PartialEq)]
pub(super) struct Filters {
    pub groups: Vec<(i32, i32)>,
    activity: i32,
    pub scope: i32,
}

pub(super) struct FilterMenu {
    pub options: Vec<Place>,
    pub active: Vec<Place>,
    pub kinds: Vec<Place>,
    pub activity: Vec<Place>,
    pub scope: Vec<Place>,
    pub unread: Option<Place>,
}

impl Filters {
    pub fn change(&mut self, w: i32, id: i32) {
        match w {
            ACTIVITY => self.activity = if self.activity == id { 0 } else { id },
            SCOPE => {
                self.scope = if self.scope == id { 0 } else { id };
                if self.scope == 4 { self.groups.clear(); self.activity = 0 }
            }
            SUBJECT | PROJECT | MONTH => {
                if let Some(i) = self.groups.iter().position(|f| *f == (w, id)) {
                    self.groups.remove(i);
                } else { self.groups.push((w, id)) }
            }
            _ => {}
        }
    }

    pub fn includes(&self, q: &data::Piece) -> bool {
        match self.scope {
            1 => !q.hidden() && !q.aside && !q.gone && !q.shut() && q.sha.len() == 64,
            2 => q.aside && !q.gone && !q.private,
            3 => q.gone && !q.private,
            4 => q.private,
            5 => q.hidden() && !q.private,
            _ => !q.hidden(),
        }
    }

    pub fn active(&self, q: &data::Piece) -> bool {
        match self.activity {
            1 => q.used().meant(2) > 0 || q.used().total > 0,
            2 => no_record(q),
            3 => q.used().starts[2] > 0,
            4 => q.finds[1] > 0,
            5 => q.finds[0] > 0,
            6 => q.used().meant(0) > 0,
            _ => true,
        }
    }

    pub fn matches(&self, q: &data::Piece, except: i32) -> bool {
        if self.groups.is_empty() { return true }
        [(SUBJECT, q.subject as i32), (PROJECT, q.project as i32), (MONTH, q.month)].into_iter().all(|(w, id)| {
            except == w || !self.groups.iter().any(|g| g.0 == w) || self.groups.contains(&(w, id))
        })
    }

    pub fn menu(&self, lines: &[Place], d: &Desk) -> FilterMenu {
        let mut active = vec![];
        let mut options = vec![];
        let mut kinds = vec![];
        let mut activity = vec![];
        let mut scope = vec![];
        let item = |what, id, name: &str, on| Place { what, id, name: name.into(), on, count: -1, ..Default::default() };
        for &(w, id) in &self.groups {
            let name = match w {
                SUBJECT => d.books.subjects.get(id as usize).cloned().unwrap_or_default(),
                PROJECT => d.books.projects.get(id as usize).cloned().unwrap_or_default(),
                _ => month_name(id, d.now),
            };
            active.push(item(w, id, if !name.is_empty() { &name } else if w == SUBJECT { "No subject" } else { "No project" }, true));
        }
        options.push(item(0, 0, "Kind", false));
        // Put "All kinds" first in the 2-column grid to match the approved popover.
        if let Some(all_line) = lines.iter().find(|p| p.what == KIND && p.id == ALL as i32) {
            let mut p = all_line.clone();
            p.name = "All kinds".into();
            p.badge = number(p.count as i64).into();
            kinds.push(p);
        }
        for p in lines.iter().filter(|p| p.what == KIND) {
            let label = if p.id == ALL as i32 {
                "All kinds"
            } else {
                if d.books.local.is_some() {
                    let Some(label)=scan::LABELS.get(p.id as usize) else {continue};
                    *label
                } else {KIND_WORDS.get(p.id as usize).copied().unwrap_or(&p.name)}
            };
            if p.on && p.id != ALL as i32 {
                active.push(item(KIND, ALL as i32, label, true));
            }
            let mut copy = p.clone();
            copy.name = label.into();
            copy.badge = number(copy.count as i64).into();
            if p.id != ALL as i32 {
                kinds.push(copy.clone());
            }
            options.push(copy);
        }
        for (w, title, current, labels, bucket) in [
            (ACTIVITY, "Activity", self.activity, &["Any activity", "Used", "No use on record", "Loaded at start", "To decide", "In use", "Used today"][..], &mut activity),
            (SCOPE, "Include", self.scope, &["All public items", "Current only", "Archived", "Gone", "Private counts", "Name only"][..], &mut scope),
        ] {
            options.push(item(0, 0, title, false));
            for (i, label) in labels.iter().enumerate() {
                let p = item(w, i as i32, label, current == i as i32);
                if p.on && i > 0 { active.push(p.clone()) }
                bucket.push(p.clone());
                options.push(p);
            }
        }
        let unread = lines.iter().find(|l| l.what == NEW).cloned().map(|mut u| {
            u.badge = number(u.count as i64).into();
            u
        });
        options.extend(lines.iter().filter(|l| l.what == NEW).cloned());
        options.push(item(GO, SHELVES, "Browse shelves", false));
        options.push(item(RESET, 0, "Clear filters", false));
        FilterMenu { options, active, kinds, activity, scope, unread }
    }
}

#[test]
fn two_projects_and_one_subject() {
    let mut f = Filters::default();
    for w in [(PROJECT, 1), (PROJECT, 3), (SUBJECT, 5)] { f.change(w.0, w.1) }
    let mut q = data::Piece { project: 3, subject: 5, ..Default::default() };
    assert!(f.matches(&q, 0));
    q.project = 1;
    assert!(f.matches(&q, 0));
    q.subject = 6;
    assert!(!f.matches(&q, 0));
    assert!(f.matches(&q, SUBJECT));
    f.change(SUBJECT, 5);
    assert!(f.matches(&q, 0));
    f.change(ACTIVITY, 2);
    assert!(f.active(&q));
    q.private = true;
    assert!(!f.active(&q) && !f.includes(&q));
    f.change(SCOPE, 4);
    assert!(f.active(&q) && f.includes(&q) && f.groups.is_empty());
}
