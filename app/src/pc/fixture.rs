//! Match tests/stage_history.py without ever mapping a test row to a running Windows program.
use super::*;

/// A browser as it is on a working day: its part, how many processes, their share of its memory and processor in
/// hundredths, and what they hold on the graphics card.
const BROWSER: [(&str, u32, u64, u64); 6] = [
    ("Tabs and extensions", 9, 68, 0),
    ("Firefox itself", 1, 17, 0),
    ("Drawing the pages", 1, 9, 380),
    ("Video and sound", 1, 3, 32),
    ("Internet connection", 1, 2, 0),
    ("Helpers", 2, 1, 0),
];

/// Its tabs opened one after another, the biggest first in the list and not the oldest.
fn browser(mb: u64, cpu: f32, first: u32) -> Vec<Part> {
    let mut id = first;
    let part = |(name, count, share, graphics): (&str, u32, u64, u64)| {
        let mut part = Part {
            name: name.into(),
            note: String::new(),
            chat: None,
            job: None,
            using: Use::default(),
            processes: Vec::new(),
        };
        for n in 0..count {
            // Each has less than the one before, and together they have exactly the part's share.
            let weights = u64::from(count * (count + 1) / 2);
            let using = Use {
                processes: 1,
                memory: ((mb << 20) * share / 100) * u64::from(count - n) / weights,
                processor: cpu * share as f32 / 100.0 * (count - n) as f32 / weights as f32,
                graphics: (graphics << 20) / u64::from(count),
                ..Default::default()
            };
            part.using.add(&using);
            part.processes.push(Process {
                key: Key {
                    id,
                    born: 134_427_456_000_000_000 + i64::from(n * 7 % count) * 11 * 600_000_000,
                },
                file: "firefox.exe".into(),
                name: String::new(),
                using,
                threads: 8,
                handles: 96,
            });
            id -= 1;
        }
        part
    };
    BROWSER.into_iter().map(part).collect()
}

pub(super) fn snapshot(labels: &[jobs::Label]) -> Snapshot {
    let mut apps = Vec::new();
    let mut jobs = Vec::new();
    let mut totals = Totals {
        memory: 32 << 30,
        promised: 29 << 30,
        promise_limit: 54 << 30,
        card: Some(card::State {
            memory: 12 << 30,
            used: 1 << 30,
            busy: 3,
            celsius: 44,
            ..Default::default()
        }),
        ..Default::default()
    };
    for (i, (name, kind, mb, cpu)) in [
        (SHARED, Kind::Shared, 6200, 2.0),
        ("T3 Code", Kind::Agents, 5200, 11.0),
        ("Windows", Kind::Windows, 3400, 4.0),
        ("Firefox", Kind::App, 1100, 1.5),
        ("Steam", Kind::App, 900, 0.2),
        ("Discord", Kind::App, 760, 0.3),
        ("Proton VPN", Kind::App, 420, 0.1),
        ("ShareX", Kind::App, 146, 0.0),
        ("PowerToys", Kind::App, 111, 0.1),
    ]
    .into_iter()
    .enumerate()
    {
        let count = if kind == Kind::Agents {
            labels.len().clamp(1, 128)
        } else {
            1
        };
        let mut using = Use::default();
        let mut parts = Vec::new();
        for n in 0..count {
            let label = if kind == Kind::Agents {
                labels.get(n)
            } else {
                None
            };
            let piece = Use {
                processes: u32::from(kind != Kind::Shared),
                memory: (mb << 20) / count as u64,
                processor: cpu / count as f32,
                ..Default::default()
            };
            using.add(&piece);
            let key = Key {
                id: u32::MAX - (i * 256 + n) as u32,
                born: 134_427_456_000_000_000,
            };
            let process = Process {
                key,
                file: format!("{name}.exe"),
                name: String::new(),
                using: piece,
                threads: 8,
                handles: 96,
            };
            let processes = if kind == Kind::Shared {
                vec![]
            } else {
                vec![process]
            };
            let job = label.and_then(|l| l.job.clone());
            if let Some(id) = &job {
                jobs.push(AtWork {
                    id: id.clone(),
                    root: key,
                    app: name.into(),
                    using: piece,
                    processes: processes.clone(),
                });
            }
            parts.push(Part {
                name: label.map_or(name, |l| &l.name).into(),
                note: label.map(|l| l.note.clone()).unwrap_or_default(),
                chat: label.map(|_| key),
                job,
                using: piece,
                processes,
            });
        }
        if name == "Firefox" {
            parts = browser(mb, cpu, u32::MAX - (i * 256) as u32);
            using = Use::default();
            parts.iter().for_each(|p| using.add(&p.using));
        }
        totals.memory_used += using.memory;
        totals.processor += using.processor;
        totals.processes += using.processes;
        totals.threads += 8 * using.processes;
        apps.push(App {
            id: name.into(),
            name: name.into(),
            kind,
            using,
            largest: parts.iter().flat_map(|p| &p.processes).map(|p| p.using.memory).max().unwrap_or(using.memory),
            program: None,
            parts,
        });
    }
    Snapshot { totals, jobs, apps }
}

#[test]
fn fixture_has_no_launch_paths_or_live_queue_process_ids() {
    let label = jobs::Label {
        process: (42, 1),
        born_100ns: None,
        name: "Fixture".into(),
        note: "Example".into(),
        job: Some("42-1".into()),
    };
    let now = snapshot(&[label]);
    assert_eq!(now.jobs[0].id, "42-1");
    assert_ne!(now.jobs[0].root.id, 42);
    assert!(now.apps.iter().all(|app| app.program.is_none()));
    assert_eq!(
        now.totals.memory_used,
        now.apps.iter().map(|a| a.using.memory).sum::<u64>()
    );
}
