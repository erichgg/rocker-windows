//! The whole thing, listening, on a clipboard of its own. His is out of reach: see [`Station`].

use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use desk_clipboard::win::{self, Station};
use desk_clipboard::{Clipboard, picture};

use crate::made::{Log, screen};
use crate::real::{memory, processor};

pub fn all() -> u8 {
    let mut bad = 0;
    let mut check = |what: &str, ok: bool| {
        println!("{}  {what}", if ok { "ok    " } else { "WRONG " });
        bad += !ok as u8;
    };
    let folder = std::env::temp_dir().join(format!("desk-clipboard-live-{}", std::process::id()));
    let (station, host) = (Station::new().expect("a clipboard of its own"), Arc::new(Log::default()));
    let before = memory();
    let clips = Clipboard::start_in(&folder, host.clone(), Some(station));
    let count = |c: &Clipboard| c.core().keeper.read().unwrap().len();
    let settle = |c: &Clipboard| {
        sleep(Duration::from_millis(300));
        c.core().keeper.finish();
    };

    check("it's off to begin with", !clips.is_on());
    station.copy(&[("text", &win::as_text("before he turned it on"))]).unwrap();
    settle(&clips);
    check("nothing is kept while it's off", count(&clips) == 0);
    clips.turn(true);
    sleep(Duration::from_millis(50));

    for gap in [10, 5, 2] {
        let from = Instant::now();
        for i in 0..100 {
            station.copy(&[("text", &win::as_text(&format!("copy number {i}, {gap} ms apart")))]).unwrap();
            sleep((Duration::from_millis(gap) * (i + 1)).saturating_sub(from.elapsed()));
        }
        let took = from.elapsed().as_millis();
        settle(&clips);
        let kept = clips.core().keeper.read().unwrap().iter().filter(|i| i.2.text.ends_with(&format!("{gap} ms apart"))).count();
        println!("        100 copies in {took} ms: {kept} kept");
        if gap == 10 {
            check("100 copies in a second are all kept", kept == 100);
        }
    }

    // 4,096 by 3,200 at four bytes each is 50 MB.
    let big = screen(4096, 3200);
    let dib = picture::to_dib(&big);
    let from = Instant::now();
    station.copy(&[("picture", &dib)]).unwrap();
    let held = from.elapsed();
    settle(&clips);
    let all = clips.core().keeper.read().unwrap();
    let kept = all.iter().find(|i| i.2.size == [4096, 3200]).cloned();
    println!("        a {:.0} MB picture was copied in {} ms, and kept {} ms after that", dib.len() as f64 / 1048576.0, held.as_millis(), (from.elapsed() - held).as_millis());
    check("a 50 MB picture is kept, and comes back the same", kept.is_some_and(|(id, _, head)| {
        let back = clips.core().keeper.back(id, &head).unwrap();
        picture::from_png(&back.png.unwrap()).unwrap().dots == big.dots
    }));
    // This program's own two copies of it would count as memory.
    drop((big, dib));
    station.copy(&[("text", &win::as_text("the last one before a restart"))]).unwrap();
    settle(&clips);
    let had = count(&clips);
    clips.stop();
    drop(clips);

    let clips = Clipboard::start_in(&folder, host.clone(), Some(station));
    check("everything is there after a restart, and it's still on", count(&clips) == had && clips.is_on());
    sleep(Duration::from_secs(2));
    let (cpu, now) = (processor(), memory());
    sleep(Duration::from_secs(20));
    println!("        listening for 20 s with nothing copied: {:.1} ms of processor time", processor() - cpu);
    println!("        memory added since the start: {:.1} MB in use, {:.1} MB in all", now.0 - before.0, now.1 - before.1);
    clips.wipe().unwrap();
    check("after wiping there's nothing left", count(&clips) == 0);
    clips.stop();
    let _ = std::fs::remove_dir_all(&folder);
    let log = host.0.lock().unwrap().join("\n");
    check("nothing went wrong", log.is_empty());
    if !log.is_empty() {
        println!("{log}");
    }
    bad
}
