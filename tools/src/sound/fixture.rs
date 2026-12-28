use std::sync::mpsc::{Receiver, channel};
use std::thread;

use super::{App, Ask, Msg, Now, Output, Sound};

pub(super) fn initial(with_apps: bool) -> Now {
    let speakers = Output { id: "speakers".into(), name: "Speakers".into() };
    let headphones = Output { id: "headphones".into(), name: "Headphones".into() };
    let app = App { key: "music".into(), name: "Music".into(), program: None, volume: 0.60,
        muted: false, on: speakers.id.clone(), own: None, stayed: false };
    Now { output: Some(speakers.id.clone()), outputs: vec![speakers, headphones], volume: 0.72,
        apps: with_apps.then_some(app).into_iter().collect(), can_move_app: with_apps,
        can_move_all: with_apps, ..Default::default() }
}

pub(super) fn start(with_apps: bool, changed: impl FnMut(Now) + Send + 'static) -> Sound {
    let (tell, inbox) = channel();
    let thread = thread::spawn(move || run(inbox, with_apps, changed));
    Sound { tell, thread: Some(thread) }
}

fn run(inbox: Receiver<Msg>, with_apps: bool, mut changed: impl FnMut(Now)) {
    let mut now = initial(with_apps);
    changed(now.clone());
    for msg in inbox {
        match msg {
            Msg::Do(ask) => {
                let before = now.clone();
                apply(&mut now, ask);
                if now != before {
                    changed(now.clone());
                }
            }
            Msg::Stop => break,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;

    #[test]
    fn fixture_volume_changes_only_its_own_devices_and_apps() {
        let (tell, hear) = channel();
        let changed = move |now| tell.send(now).unwrap();
        let sound = if crate::only_looking() {
            let lines = super::super::check();
            assert_eq!(lines[0].1.as_deref(), Ok("2 fixture outputs, 1 fixture app"));
            Sound::start(Arc::new(|_| {}), changed)
        } else {
            start(true, changed)
        };
        let ask = sound.asker();
        let next = || hear.recv_timeout(Duration::from_secs(3)).unwrap();
        let now = next();
        assert_eq!(now.outputs.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), ["speakers", "headphones"]);
        assert_eq!(now.apps[0].program, None);

        ask(Ask::Volume(None, 0.25));
        assert_eq!(next().volume, 0.25);
        ask(Ask::Mute(None, true));
        assert!(next().muted);
        ask(Ask::Volume(Some("music".into()), 0.4));
        let now = next();
        assert_eq!((now.volume, now.apps[0].volume), (0.25, 0.4));
        ask(Ask::Mute(Some("music".into()), true));
        assert!(next().apps[0].muted);

        ask(Ask::MoveAll("outside-the-fixture".into()));
        ask(Ask::MoveAll("headphones".into()));
        let now = next();
        assert_eq!(now.output.as_deref(), Some("headphones"));
        assert_eq!(now.apps[0].on, "headphones");
        ask(Ask::MoveApp("music".into(), Some("speakers".into())));
        let now = next();
        assert_eq!(now.output.as_deref(), Some("headphones"));
        assert_eq!(now.apps[0].on, "speakers");
        ask(Ask::MoveApp("music".into(), None));
        assert_eq!(next().apps[0].on, "headphones");

        let (tell, hear) = channel();
        let changed = move |now| tell.send(now).unwrap();
        let _filtered = if crate::only_looking() {
            Sound::among(Arc::new(|_| {}), Some(vec![std::process::id()]), changed)
        } else {
            start(false, changed)
        };
        let filtered = hear.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(filtered.apps.is_empty() && !filtered.can_move_all);
        assert_eq!(filtered.volume, 0.72);
    }
}

fn apply(now: &mut Now, ask: Ask) {
    let has_output = |id: &str| now.outputs.iter().any(|o| o.id == id);
    match ask {
        Ask::Volume(None, v) if now.can_move_all => now.volume = v.clamp(0.0, 1.0),
        Ask::Mute(None, on) if now.can_move_all => now.muted = on,
        Ask::Volume(Some(key), v) => {
            if let Some(app) = now.apps.iter_mut().find(|a| a.key == key) {
                app.volume = v.clamp(0.0, 1.0);
            }
        }
        Ask::Mute(Some(key), on) => {
            if let Some(app) = now.apps.iter_mut().find(|a| a.key == key) {
                app.muted = on;
            }
        }
        Ask::MoveApp(key, to) if to.as_deref().is_none_or(has_output) => {
            if let Some(app) = now.apps.iter_mut().find(|a| a.key == key) {
                app.on = to.as_ref().or(now.output.as_ref()).cloned().unwrap_or_default();
                app.own = to;
            }
        }
        Ask::MoveAll(to) if now.can_move_all && has_output(&to) => {
            now.output = Some(to.clone());
            for app in now.apps.iter_mut().filter(|a| a.own.is_none()) {
                app.on.clone_from(&to);
            }
        }
        _ => {}
    }
}
