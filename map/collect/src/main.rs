use collect::{Collector, usage};
use std::{io, time::Instant};

fn main() -> io::Result<()> {
    if std::env::args().nth(1).as_deref() == Some("--sign-in-once") {
        return collect::sign_in_once().map_err(io::Error::other);
    }
    let mut c = Collector::local()?;
    let output = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from)
        .ok_or(io::ErrorKind::NotFound)?.join("Rocker Map/map.json");
    if matches!(
        std::env::args().nth(1).as_deref(),
        None | Some("--watch-seconds" | "--twice")
    ) {
        let seconds = match std::env::args().nth(1).as_deref() {
            None => 0,
            Some("--twice") => 12,
            _ => std::env::args()
                .nth(2)
                .and_then(|v| v.parse::<u64>().ok())
                .filter(|v| *v <= 86400)
                .ok_or(io::ErrorKind::InvalidInput)?,
        };
        let started = Instant::now();
        let before = usage()?.1;
        let mut status = None;
        let mut first = false;
        let stats = c.watch(std::time::Duration::from_secs(seconds), |map| {
            let s = &map.sources["shell"];
            if status != Some((s.status, s.reason.clone())) {
                println!(
                    "T3 shell {} {}",
                    s.status,
                    s.reason.as_deref().unwrap_or("")
                );
                status = Some((s.status, s.reason.clone()));
            }
            map.save(&output)?;
            if !first {
                first = true;
                println!(
                    "First snapshot {} ms, {} bytes read",
                    started.elapsed().as_millis(),
                    usage()?.1 - before
                );
            }
            Ok(())
        })?;
        println!("{stats:?} peak {:.1} MB", usage()?.0 as f64 / 1e6);
        return Ok(());
    }
    let rounds = match std::env::args().nth(1).as_deref() {
        Some("--database-twice") => 2,
        Some("--database") => 1,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Use --twice, --watch-seconds N or --database.",
            ));
        }
    };
    for n in 1..=rounds {
        if n == 2 {
            std::thread::sleep(std::time::Duration::from_secs(10));
        }
        let (_, reads, cpu) = usage()?;
        let timer = Instant::now();
        let map = c.write(&output)?;
        let elapsed = timer.elapsed().as_secs_f64();
        let (peak, after, used) = usage()?;
        println!(
            "refresh {n}: {elapsed:.3}s, {:.3}s CPU, peak {:.2} MB, {:.2} MB read (collector process)",
            used - cpu,
            peak as f64 / 1e6,
            (after - reads) as f64 / 1e6
        );
        println!("kinds {:?}\nhomes {:?}", map.counts, map.homes);
        for (key, src) in &map.sources {
            if let Some(why) = &src.reason {
                println!("{} {} ({why})", key.split(':').next().unwrap(), src.status);
            }
        }
    }
    Ok(())
}
