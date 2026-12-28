//! Made-up microphones, for tests and pictures. Nothing that uses these can reach a real one.

use std::sync::{Arc, Mutex, MutexGuard};

use crate::device::Given;
use crate::keep::{Devices, Use};
use crate::record::Record;
use crate::who::Who;
use crate::{Link, Mic};

#[derive(Default)]
pub struct World {
    pub mics: Vec<Mic>,
    pub uses: Vec<Use>,
    pub running: Vec<Who>,
    pub unread: usize,
    pub down: bool,
    pub stubborn: Vec<String>,
    /// Every change that was made, in order.
    pub writes: Vec<(String, bool)>,
    /// What the icon would have shown, and what the volume was set to.
    pub said: Vec<String>,
    pub volume: f32,
}

impl World {
    /// One microphone, one app that's listening, one that isn't, and one that has it closed.
    pub fn usual() -> World {
        World { mics: vec![mic("a")], uses: vec![using("Recorder", "a", true), using("T3 Code", "a", false)], running: vec![who("Epic Games")], volume: 1.0, ..Default::default() }
    }
}

#[derive(Clone, Default)]
pub struct Made(Arc<Mutex<World>>);

impl Made {
    pub fn new(world: World) -> Made {
        Made(Arc::new(Mutex::new(world)))
    }

    pub fn get(&self) -> MutexGuard<'_, World> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Made {
    /// What a screen would be told about it, without a thread that watches.
    pub fn now(&self) -> crate::Now {
        // On a line of its own, so the lock is let go before the keeper asks for it.
        let known = Record::of(&self.get().running);
        crate::keep::Keeper::new(self.clone(), std::sync::Arc::new(|_: &str| {}), known, false).now()
    }
}

impl Devices for Made {
    fn find_mics(&mut self) -> Result<usize, String> {
        let w = self.get();
        if w.down { Err("the service is down".into()) } else { Ok(w.unread) }
    }
    fn find_uses(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn opened(&mut self, _: &str, _: Given) -> Result<(), String> {
        Ok(())
    }
    fn mics(&self) -> Vec<Mic> {
        let w = self.get();
        if w.down { vec![] } else { w.mics.clone() }
    }
    fn uses(&self) -> Vec<Use> {
        self.get().uses.clone()
    }
    fn set_mute(&mut self, mic: &str, on: bool) -> Result<(), String> {
        let mut w = self.get();
        w.writes.push((mic.into(), on));
        if w.stubborn.iter().any(|m| m == mic) {
            return Err("it won't".into());
        }
        w.mics.iter_mut().find(|m| m.id == mic).ok_or("gone")?.muted = Some(on);
        Ok(())
    }
    fn running(&self, _: &Record) -> Vec<Who> {
        self.get().running.clone()
    }
}

pub fn mic(id: &str) -> Mic {
    Mic { id: id.into(), name: "Microphone".into(), by: "Realtek(R) Audio".into(), link: Link::BuiltIn, muted: Some(false), mutes_itself: Some(true), undone: None }
}

pub fn who(name: &str) -> Who {
    Who { key: format!("d:\\{}.exe", name.to_lowercase()), name: name.into(), program: Some(format!("D:\\{name}.exe")) }
}

pub fn using(name: &str, mic: &str, listening: bool) -> Use {
    Use { who: who(name), mic: mic.into(), listening, shared: false }
}
