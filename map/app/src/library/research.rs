//! Research is a projection of the reviewed index. Never open the raw decision ledger.
//! Old free-form entries remain usable. Only explicit comparison evidence can name a winner.
use super::{Books, Library, Page, RESEARCH, STATES, data, page, put};
use crate::{ResearchDetail, ResearchRow};
use slint::{ComponentHandle, Model, SharedString};
use std::collections::HashMap;

const AREAS: &[&str] = &[
    "All areas",
    "Current default",
    "Trial winner",
    "Trade-off",
    "Open question",
];
const STAGES: &[&str] = &[
    "All stages",
    "Needs test",
    "Read only",
    "Tested",
    "In use",
    "Turned down",
    "Waiting",
];

#[derive(Default, Clone, PartialEq)]
pub(super) struct View {
    pub query: String,
    pipeline: bool,
    filter: usize,
    sort: i32,                           // signed, one-based
    pub(super) selected: Option<String>, // stable find id, never the title or position
}

struct Record<'a> {
    index: usize,
    find: &'a data::Find,
    report: Option<&'a data::Piece>,
    area: &'a str,
    work: &'a str,
    tool: &'a str,
    stage: &'static str,
    fields: HashMap<String, &'a str>,
    note: String,
}

fn web(text: &str) -> Option<&str> {
    text.split_whitespace()
        .map(|s| {
            let s = s.split_once("](").map_or(s, |(_, url)| url);
            s.trim_matches(['<', '>', '(', ')', ',', '.', '"'])
        })
        .find(|s| !s.contains(['@', '\\', '\'', '"']) && page::on_the_web(s))
}

fn known_field(key: &str) -> bool {
    matches!(
        key,
        "area"
            | "workload"
            | "tool"
            | "stage"
            | "verdict"
            | "conditions"
            | "result"
            | "compared"
            | "against"
            | "reopen"
            | "next"
            | "source"
            | "proof"
            | "history"
            | "follow-up"
            | "trade-off"
    )
}

// The producer keeps the original, then separates its reviewed metadata with a blank line.
pub(super) fn original(text: &str) -> &str {
    let Some((finding, suffix)) = text.rsplit_once("\n\n") else {
        return text;
    };
    if !finding.is_empty()
        && !suffix.is_empty()
        && suffix.lines().all(|line| {
            line.split_once(':').is_some_and(|(k, v)| {
                known_field(&k.trim().to_ascii_lowercase()) && !v.trim().is_empty()
            })
        })
    {
        finding
    } else {
        text
    }
}

impl<'a> Record<'a> {
    fn get(&self, key: &str) -> &'a str {
        self.fields.get(key).copied().unwrap_or("")
    }
    fn parse(b: &'a Books, index: usize) -> Option<Self> {
        let f = b.finds.get(index)?;
        let report = if f.piece == 0 {
            None
        } else {
            let q = b.pieces.get(*b.at.get(&f.piece)? as usize)?;
            if q.hidden() {
                return None;
            }
            Some(q)
        };
        let mut fields = HashMap::new();
        let mut body = vec![];
        for part in f
            .text
            .split(['|', '\n'])
            .map(str::trim)
            .filter(|x| !x.is_empty())
        {
            if let Some((k, v)) = part.split_once(':') {
                let key = k.trim().to_ascii_lowercase();
                if known_field(&key) && !v.trim().is_empty() && !fields.contains_key(&key) {
                    fields.insert(key, v.trim());
                    continue;
                }
            }
            body.push(part)
        }
        let field = |k: &str| fields.get(k).copied().unwrap_or("");
        let work = field("workload");
        let mut area = field("area");
        if area.is_empty() {
            area = report
                .and_then(|q| {
                    b.subjects
                        .get(q.subject as usize)
                        .filter(|s| !s.is_empty())
                        .or_else(|| b.projects.get(q.project as usize).filter(|s| !s.is_empty()))
                })
                .map(String::as_str)
                .unwrap_or("Unassigned");
        }
        let tool = fields.get("tool").copied().unwrap_or_else(|| {
            let text = body.first().copied().unwrap_or(f.text.as_str());
            text.split_once(": ")
                .map(|(name, _)| name)
                .filter(|s| !s.is_empty() && s.len() < 64)
                .unwrap_or(if text.is_empty() {
                    "Unnamed finding"
                } else {
                    text
                })
        });
        let stage = if f.state == 0 {
            STAGES[4]
        } else if field("stage").eq_ignore_ascii_case("read only") {
            STAGES[2]
        } else if field("stage").eq_ignore_ascii_case("tested")
            || (!field("conditions").is_empty() && !field("result").is_empty())
        {
            STAGES[3]
        } else {
            match f.state {
                3 => STAGES[5],
                2 => STAGES[6],
                _ => STAGES[1],
            }
        };
        Some(Self {
            index,
            find: f,
            report,
            area,
            work,
            tool,
            stage,
            fields,
            note: body.join("\n"),
        })
    }
    fn source(&self) -> Option<&'a str> {
        web(self.get("source")).or_else(|| {
            self.find
                .text
                .split(['|', '\n'])
                .filter(|s| {
                    let label = s
                        .split_once(':')
                        .map_or("", |(k, _)| k.trim())
                        .to_ascii_lowercase();
                    !known_field(&label)
                })
                .find_map(web)
        })
    }
    fn follow(&self) -> Option<&'a str> {
        ["follow-up", "next", "reopen"]
            .into_iter()
            .find_map(|k| web(self.get(k)))
    }
    fn implementation(&self, b: &Books) -> Option<usize> {
        let file = self.find.place.trim().replace('\\', "/");
        if file.is_empty() || file.contains(['?', '*']) {
            return None;
        }
        let mut matching = b.pieces.iter().enumerate().filter(|(_, q)| {
            if q.hidden() || q.gone || q.shut() || q.sha.len() != 64 {
                return false;
            }
            q.path.eq_ignore_ascii_case(&file)
                || self.report.is_some_and(|r| {
                    r.project == q.project
                        && b.projects
                            .get(q.project as usize)
                            .is_some_and(|p| !p.is_empty())
                        && q.path
                            .to_ascii_lowercase()
                            .ends_with(&format!("/{}", file.to_ascii_lowercase()))
                })
        });
        let (first, _) = matching.next()?;
        matching.next().is_none().then_some(first)
    }
    fn winner(&self, group: &[&Record]) -> bool {
        let rival = self.get("against");
        self.get("verdict").eq_ignore_ascii_case("trial winner")
            && matches!(self.stage, "Tested" | "In use")
            && self.find.state != 3
            && !self.work.is_empty()
            && ["conditions", "result", "compared", "against"]
                .iter()
                .all(|k| !self.get(k).is_empty())
            && group.iter().any(|r| {
                !self.tool.eq_ignore_ascii_case(r.tool) && r.tool.eq_ignore_ascii_case(rival)
            })
    }
    fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || [self.area, self.work, self.tool]
                .iter()
                .any(|s| s.to_lowercase().contains(query))
            || (self.get("tool").is_empty() && self.find.text.to_lowercase().contains(query))
    }
}

fn tone(s: &str) -> i32 {
    match s {
        "In use" | "Trial winner" => 1,
        "Trade-off" | "Open question" | "Needs test" => 2,
        "Read only" | "Turned down" | "Waiting" => 3,
        _ => 0,
    }
}

fn summary<'a>(group: &[&Record<'a>]) -> (&'a str, &'static str) {
    let mut used: Vec<_> = group
        .iter()
        .filter(|r| r.find.state == 0)
        .map(|r| r.tool)
        .collect();
    used.sort_unstable();
    used.dedup();
    let pick = match &used[..] {
        [] => "No winner",
        [name] => *name,
        _ => "Several in use",
    };
    let trial: Vec<_> = group.iter().filter(|r| r.winner(group)).collect();
    let evidence = if group.iter().any(|r| {
        r.find.state != 3
            && (r.get("verdict").eq_ignore_ascii_case("trade-off")
                || !r.get("trade-off").is_empty())
    }) {
        AREAS[3]
    } else if trial.len() == 1 && (used.is_empty() || pick == trial[0].tool) {
        return (trial[0].tool, AREAS[2]);
    } else if used.len() == 1 && !group[0].work.is_empty() && trial.is_empty() {
        AREAS[1]
    } else {
        AREAS[4]
    };
    (pick, evidence)
}

fn row(id: usize, a: &str, b: &str, c: &str) -> ResearchRow {
    ResearchRow {
        id: id as i32,
        first: a.into(),
        second: b.into(),
        status: c.into(),
        tone: tone(c),
        ..Default::default()
    }
}

impl View {
    pub fn show(&mut self, b: &Books, p: &Page) {
        let filters = if self.pipeline { STAGES } else { AREAS };
        p.set_pipeline(self.pipeline);
        p.set_research_sort(self.sort);
        p.set_research_filter(self.filter as i32);
        put(
            p.get_research_filters(),
            filters.iter().map(|s| SharedString::from(*s)).collect(),
            |v| p.set_research_filters(v),
        );
        let records: Vec<_> = (0..b.finds.len())
            .filter_map(|i| Record::parse(b, i))
            .collect();
        let mut groups: Vec<Vec<&Record>> = Vec::new();
        let mut keys = HashMap::new();
        let mut workloads = HashMap::<String, usize>::new();
        for r in &records {
            let key = (r.area.to_lowercase(), r.work.to_lowercase());
            let i = *keys.entry(key).or_insert_with(|| {
                *workloads.entry(r.area.to_lowercase()).or_default() += 1;
                groups.push(Vec::new());
                groups.len() - 1
            });
            groups[i].push(r);
        }
        let query = self.query.trim().to_lowercase();
        let mut rows = vec![];
        let mut choices = Vec::new();
        let mut selected = None;
        let mut first = None;
        for group in &mut groups {
            group.sort_by_key(|r| r.find.state != 0);
            let (pick, evidence) = summary(group);
            let start = rows.len();
            let mut matched = None;
            for r in group.iter().copied() {
                let status = if self.pipeline { r.stage } else { evidence };
                let filter = filters[self.filter];
                if self.filter != 0
                    && status != filter
                    && !(self.pipeline && filter == STATES[r.find.state].1)
                {
                    continue;
                }
                if !r.matches(&query) {
                    continue;
                }
                if self.pipeline || rows.len() == start {
                    let status = if self.pipeline && self.filter >= 5 {
                        filter
                    } else {
                        status
                    };
                    let mut line = if self.pipeline {
                        row(r.index, r.tool, r.area, status)
                    } else {
                        row(r.index, r.area, pick, status)
                    };
                    if workloads[&r.area.to_lowercase()] > 1 && !r.work.is_empty() {
                        if self.pipeline {
                            line.second = slint::format!("{} · {}", r.area, r.work)
                        } else {
                            line.first = slint::format!("{} · {}", r.area, r.work)
                        }
                    }
                    rows.push(line);
                }
                if matched.is_none() || self.selected.as_ref() == Some(&r.find.id) {
                    matched = Some(r);
                }
            }
            if let Some(r) = matched {
                let current = self.selected.as_ref() == Some(&r.find.id);
                if current || first.is_none() {
                    first = Some(r);
                    choices = group.clone();
                    selected = Some(if self.pipeline {
                        r.index
                    } else {
                        rows[start].id as usize
                    });
                }
            }
        }
        if self.sort != 0 {
            rows.sort_by_cached_key(|r| match self.sort.abs() {
                1 => r.first.to_lowercase(),
                2 => r.second.to_lowercase(),
                _ => r.status.to_lowercase(),
            });
            if self.sort < 0 {
                rows.reverse()
            }
        }
        let pos = rows.iter().position(|r| Some(r.id as usize) == selected);
        p.set_research_at(pos.map_or(-1, |i| i as i32));
        p.set_found(slint::format!("{} found", rows.len()));
        p.set_research_count(slint::format!(
            "{} {}",
            rows.len(),
            match (self.pipeline, rows.len()) {
                (true, 1) => "research record",
                (true, _) => "research records",
                (false, 1) => "area",
                _ => "areas",
            }
        ));
        put(p.get_research_rows(), rows, |v| p.set_research_rows(v));
        let Some(r) = first else {
            p.set_research_detail(Default::default());
            p.set_alternatives(Default::default());
            return;
        };
        self.selected = Some(r.find.id.clone());
        p.set_choice_at(
            choices
                .iter()
                .position(|c| c.index == r.index)
                .unwrap_or_default() as i32,
        );
        let alternatives = choices
            .iter()
            .map(|c| {
                let mut v = row(c.index, c.tool, "", c.stage);
                v.active = c.index == r.index;
                v
            })
            .collect();
        put(p.get_alternatives(), alternatives, |v| {
            p.set_alternatives(v)
        });
        let mut proof = vec![];
        if !r.note.is_empty() {
            proof.push(r.note.clone())
        }
        for (key, title) in [
            ("conditions", "Conditions"),
            ("against", "Compared with"),
            ("result", "Result"),
            ("trade-off", "Trade-off"),
            ("proof", "Proof"),
        ] {
            if !r.get(key).is_empty() {
                proof.push(format!("{title} · {}", r.get(key)))
            }
        }
        if !r.find.why.is_empty() {
            proof.push(format!("{} · {}", STATES[r.find.state].1, r.find.why))
        }
        if proof.is_empty() {
            proof.push("No result recorded.".into())
        }
        let mut next = vec![];
        for (key, title) in [
            ("next", ""),
            ("reopen", "Reopen · "),
            ("follow-up", "Follow-up · "),
        ] {
            if !r.get(key).is_empty() {
                next.push(format!("{title}{}", r.get(key)))
            }
        }
        if next.is_empty() {
            next.push("No follow-up recorded. Roadmap holds the timing.".into())
        }
        let state = STATES[r.find.state].1;
        let mut trace = vec![];
        if r.stage != state {
            trace.push(format!("Decision · {state}"))
        }
        trace.push(format!("Last comparison · {}", known(r.get("compared"))));
        if !r.get("history").is_empty() {
            trace.push(format!("History · {}", r.get("history")))
        }
        let source = r.source();
        if !r.get("verdict").is_empty() && !r.winner(&choices) {
            trace.push(format!(
                "Reported verdict · {} (no verified winner here)",
                r.get("verdict")
            ))
        }
        trace.push(format!(
            "Source · {}",
            known(source.unwrap_or_else(|| r.get("source")))
        ));
        trace.push(format!("Implementation · {}", known(&r.find.place)));
        let report = r
            .report
            .filter(|q| !q.gone && !q.shut() && q.sha.len() == 64);
        trace.push(match r.report {
            Some(q) => format!(
                "Report · {}{}",
                q.title,
                if report.is_some() {
                    ""
                } else {
                    " (unavailable)"
                }
            ),
            None => "No linked report.".into(),
        });
        let detail = ResearchDetail {
            id: r.index as i32,
            area: r.area.into(),
            workload: if r.work.is_empty() {
                "Workload not recorded".into()
            } else {
                r.work.into()
            },
            tool: r.tool.into(),
            stage: r.stage.into(),
            tone: tone(r.stage),
            proof: proof.join("\n").into(),
            next: next.join("\n").into(),
            trace: trace.join("\n").into(),
            report: report.is_some(),
            source: source.is_some(),
            proof_link: web(r.get("proof")).is_some(),
            follow_link: r.follow().is_some(),
            implementation: r.implementation(b).is_some(),
        };
        if p.get_research_detail() != detail {
            p.set_research_detail(detail)
        }
    }
}

fn known(s: &str) -> &str {
    if s.is_empty() { "Not recorded" } else { s }
}

pub(super) fn clear(p: &Page) {
    p.set_research_rows(Default::default());
    p.set_research_detail(Default::default());
    p.set_alternatives(Default::default());
    p.set_research_at(-1);
    p.set_research_count(Default::default());
}

impl Library {
    pub(super) fn research_action(&mut self, action: &str, n: i32) {
        if self.here.page != RESEARCH || !self.trouble.is_empty() {
            return;
        }
        let Some(ui) = self.ui.upgrade() else { return };
        let p = ui.global::<Page>();
        let view = &mut self.here.research;
        let b = &self.desk.books;
        match action {
            "mode" => {
                view.pipeline = n == 1;
                view.filter = 0;
                view.sort = 0;
            }
            "filter" if (0..p.get_research_filters().row_count() as i32).contains(&n) => {
                view.filter = n as usize
            }
            "sort" if (1..=3).contains(&n) => view.sort = if view.sort == n { -n } else { n },
            "reset" => *view = View::default(),
            "row" | "alternative" | "step" => {
                let index = if action == "step" {
                    let at = (p.get_research_at() + n).max(0);
                    let Some(row) = p.get_research_rows().row_data(at as usize) else {
                        return;
                    };
                    row.id
                } else {
                    n
                };
                let Some(r) = Record::parse(b, index as usize) else {
                    return;
                };
                if action == "alternative" {
                    view.query.clear();
                    if view.pipeline {
                        view.filter = 0;
                    }
                }
                view.selected = Some(r.find.id.clone());
            }
            "source" | "report" | "implementation" | "proof" | "follow"
                if p.get_research_at() >= 0 =>
            {
                let Some(r) = Record::parse(b, p.get_research_detail().id as usize) else {
                    return;
                };
                if view.selected.as_ref() != Some(&r.find.id)
                    || data::closed()
                    || self.stamp != data::stamp()
                    || self.newer.is_some()
                {
                    self.note = (
                        "The index changed. Refresh before opening evidence.".into(),
                        false,
                    );
                    return;
                }
                if matches!(action, "source" | "proof" | "follow") {
                    let url = match action {
                        "proof" => web(r.get("proof")),
                        "follow" => r.follow(),
                        _ => r.source(),
                    };
                    if let Some(s) = url.map(str::to_owned) {
                        self.link(&s)
                    }
                } else {
                    let i = if action == "report" {
                        b.at.get(&r.find.piece).copied()
                    } else {
                        r.implementation(b).map(|i| i as u32)
                    };
                    if let Some(i) = i.filter(|i| data::clear_now(&b.pieces[*i as usize])) {
                        self.read(i)
                    } else {
                        self.note = ("No checked copy is available.".into(), false)
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn books(rows: &[(&str, usize)]) -> Books {
        let mut b = Books::default();
        b.finds = rows
            .iter()
            .enumerate()
            .map(|(i, (text, state))| data::Find {
                id: i.to_string(),
                piece: 0,
                text: text.to_string(),
                state: *state,
                why: String::new(),
                place: String::new(),
            })
            .collect();
        b
    }

    #[test]
    fn a_default_is_not_a_trial_and_a_rejected_winner_is_history() {
        let b = books(&[
            ("Tool: First | Workload: Check | Verdict: Trial winner", 0),
            (
                "Tool: Second | Workload: Check | Verdict: Trial winner | Against: First | Conditions: Dry | Compared: June | Result: 8/9",
                3,
            ),
            (
                "Tool: Third | Workload: Check | Verdict: Trial winner | Against: Absent | Conditions: Dry | Compared: June | Result: 8/9",
                1,
            ),
        ]);
        let rows: Vec<_> = (0..3).map(|i| Record::parse(&b, i).unwrap()).collect();
        assert_eq!(
            summary(&rows.iter().collect::<Vec<_>>()),
            ("First", "Current default")
        );
        assert_eq!(
            summary(&[&rows[1], &rows[2]]),
            ("No winner", "Open question")
        );
    }

    #[test]
    fn free_text_uses_only_reviewed_fields_and_an_unknown_stage_stays_open() {
        let mut b = books(&[("Rivet: a quieter fit.", 1)]);
        b.subjects.push("Shipbuilding".into());
        b.projects.push("Quay".into());
        b.pieces.push(data::Piece {
            id: 5,
            title: "Round heads".into(),
            ..Default::default()
        });
        b.at.insert(5, 0);
        b.finds[0].piece = 5;
        let r = Record::parse(&b, 0).unwrap();
        assert_eq!((r.area, r.work, r.tool), ("Shipbuilding", "", "Rivet"));
        assert!(r.matches("quieter"));
        assert_eq!(summary(&[&r]), ("No winner", "Open question"));
        b.pieces[0].private = true;
        assert!(Record::parse(&b, 0).is_none());
        b.at.clear();
        assert!(Record::parse(&b, 0).is_none());
    }

    #[test]
    fn producer_suffix_is_visible_only_in_research() {
        let text = "The old short finding.\n\nConditions: Small sample\nResult: 4 of 8\nProof: https://example.org/proof\nHistory: Earlier run 2 of 8\nFollow-up: Check again.";
        let b = books(&[(text, 3)]);
        let r = Record::parse(&b, 0).unwrap();
        assert_eq!(r.stage, "Tested");
        assert_eq!(r.find.state, 3);
        assert_eq!(r.get("history"), "Earlier run 2 of 8");
        assert_eq!(r.source(), None);
        assert_eq!(original(text), "The old short finding.");
        assert_eq!(original("First\n\nMore text"), "First\n\nMore text");
    }

    #[test]
    fn links_do_not_turn_arbitrary_code_or_paths_into_launch_actions() {
        assert_eq!(
            web("See [data](https://example.org/page)."),
            Some("https://example.org/page")
        );
        for text in [
            "file:///x",
            "https://test.internal",
            "https://user@example.org",
            "javascript:alert(1)",
            "http://localhost:9042",
            "https://127.0.0.1",
        ] {
            assert_eq!(web(text), None);
        }
    }
}
