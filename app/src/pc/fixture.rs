//! Match tests/stage_history.py without ever mapping a test row to a running Windows program.
use super::*;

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
        totals.memory_used += using.memory;
        totals.processor += using.processor;
        totals.processes += using.processes;
        totals.threads += 8 * using.processes;
        apps.push(App {
            name: name.into(),
            kind,
            using,
            largest: parts[0].using.memory,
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
