//! How loud each app is, and where it plays. One thread does all of it, and only while the panel is open. It sleeps until
//! Windows says that something changed, so nothing is asked over and over.
//!
//! Everything here is documented by Microsoft, except the choice of output, which is in route.rs.

mod route;
mod watch;
#[cfg(not(feature = "released"))]
mod fixture;

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Devices::FunctionDiscovery::{PKEY_Device_DeviceDesc, PKEY_DeviceInterface_FriendlyName};
use windows::Win32::Foundation::{PROPERTYKEY, S_OK};
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioEndpointVolumeCallback};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc, PropVariantToUInt32};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, STGM_READ};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::core::{GUID, HRESULT, Interface, PWSTR, Result};

use crate::{Log, program};

/// Sent along with one reader's own changes, so hearing about them again doesn't look like someone else's. Each reader has
/// its own, because the main window and the tray's panel can both be open and have to hear each other.
fn own_mark() -> GUID {
    static READERS: AtomicU32 = AtomicU32::new(0);
    let reader = READERS.fetch_add(1, Ordering::Relaxed) as u128;
    GUID::from_u128(0x8c1c7f0e_5a53_4c39_0000_000000000000 | (std::process::id() as u128) << 32 | reader)
}
/// The key of Windows' own dings.
pub const WINDOWS: &str = "windows";
/// Windows' own number for "not found".
const NOT_THERE: HRESULT = HRESULT(0x80070490u32 as i32);
/// How long an app gets to follow a new choice before the panel says it stayed.
const FOLLOW: Duration = Duration::from_millis(2500);

/// Something that plays sound: speakers, a monitor, or headphones.
#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    pub id: String,
    pub name: String,
    /// Its own volume, 0 to 1, and whether it's muted. None when Windows couldn't say this time.
    pub level: Option<(f32, bool)>,
}

impl Output {
    /// The first word or two, for beside an app's name.
    pub fn short(&self) -> &str {
        self.name.split(',').next().unwrap_or(&self.name)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct App {
    /// Its program file in lower case, or WINDOWS.
    pub key: String,
    pub name: String,
    pub program: Option<String>,
    /// 0 to 1.
    pub volume: f32,
    pub muted: bool,
    /// The output it's playing on now.
    pub on: String,
    /// The output he picked for it. None when it follows everything else.
    pub own: Option<String>,
    /// He sent it somewhere and it's still playing where it was. Some apps have an output setting of their own.
    pub stayed: bool,
    /// It's making sound now.
    pub playing: bool,
    /// It has made sound since the panel opened. One that hasn't only has a volume waiting for it.
    pub heard: bool,
}

/// Everything the panel shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Now {
    pub outputs: Vec<Output>,
    /// The default output, only when its volume and mute controls can both be read.
    pub output: Option<String>,
    pub volume: f32,
    pub muted: bool,
    pub apps: Vec<App>,
    /// Whether Windows still lets an app, or everything, be sent elsewhere.
    pub can_move_app: bool,
    pub can_move_all: bool,
    /// An action failed, or some levels couldn't be read this time.
    pub wrong: Option<String>,
}

/// What wakes the thread.
pub(crate) enum Msg {
    /// A volume or a mute, or an app started or stopped playing.
    Levels,
    /// An app or an output came or went, so the list has to be made again.
    List,
    Do(Ask),
    Stop,
}

/// What he can change. An app is named by its key. None is everything.
#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    Volume(Option<String>, f32),
    Mute(Option<String>, bool),
    /// One output's own volume, by its id, whether or not it's the one in use.
    OutputVolume(String, f32),
    /// Unmute one output, by its id, because he raised it.
    OutputHeard(String),
    /// The app, and the output it should use, or None to follow everything else.
    MoveApp(String, Option<String>),
    MoveAll(String),
}

/// While this is alive, the panel is told about every change. Dropping it ends the thread and lets go of everything.
pub struct Sound {
    tell: Sender<Msg>,
    thread: Option<JoinHandle<()>>,
}

impl Sound {
    /// `changed` is called on another thread: first with what there is, and then after every change.
    pub fn start(log: Log, changed: impl FnMut(Now) + Send + 'static) -> Sound {
        Sound::among(log, None, changed)
    }

    /// The same, but only able to see and change the sound of these processes. For tests, so they can't touch his.
    pub fn among(log: Log, only: Option<Vec<u32>>, mut changed: impl FnMut(Now) + Send + 'static) -> Sound {
        #[cfg(not(feature = "released"))]
        if crate::only_looking() {
            return fixture::start(only.is_none(), changed);
        }
        let (tell, inbox) = channel();
        let sender = tell.clone();
        let thread = thread::spawn(move || unsafe {
            let com = CoInitializeEx(None, COINIT_MULTITHREADED);
            if let Err(e) = run(sender, inbox, &log, only, &mut changed) {
                log(&format!("FAILED volume: {e}"));
                changed(Now { wrong: Some("Windows' sound service isn't answering.".into()), ..Default::default() });
            }
            if com.is_ok() {
                CoUninitialize();
            }
        });
        Sound { tell, thread: Some(thread) }
    }

    /// What to call with anything he changes. It does nothing once this has been dropped.
    pub fn asker(&self) -> impl Fn(Ask) + 'static {
        let tell = self.tell.clone();
        move |what| {
            let _ = tell.send(Msg::Do(what));
        }
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        let _ = self.tell.send(Msg::Stop);
        let _ = self.thread.take().map(|t| t.join());
    }
}

/// One output, and the calls that hear about it.
struct Place {
    output: Output,
    manager: IAudioSessionManager2,
    volume: IAudioEndpointVolume,
    volume_told: IAudioEndpointVolumeCallback,
    session_told: IAudioSessionNotification,
}

impl Place {
    unsafe fn level(&self) -> Option<(f32, bool)> {
        unsafe { Some((self.volume.GetMasterVolumeLevelScalar().ok()?, self.volume.GetMute().ok()?.as_bool())) }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        unsafe {
            let _ = self.volume.UnregisterControlChangeNotify(&self.volume_told);
            let _ = self.manager.UnregisterSessionNotification(&self.session_told);
        }
    }
}

/// One stream of sound. An app can have several, on one output or on more.
struct Stream {
    key: String,
    process: u32,
    on: String,
    control: IAudioSessionControl2,
    volume: ISimpleAudioVolume,
    told: IAudioSessionEvents,
}

impl Drop for Stream {
    fn drop(&mut self) {
        unsafe {
            let _ = self.control.UnregisterAudioSessionNotification(&self.told);
        }
    }
}

struct Work {
    tell: Sender<Msg>,
    ours: GUID,
    list: IMMDeviceEnumerator,
    only: Option<Vec<u32>>,
    streams: Vec<Stream>,
    places: Vec<Place>,
    output: Option<String>,
    /// The apps to show, with their names: the ones playing first, then the quiet ones, then whatever comes later. One
    /// that starts or stops while the panel is open stays in its place, so a row never moves away from under the pointer.
    listed: Vec<(String, String, Option<String>)>,
    /// The ones that have made sound since the panel opened.
    heard: HashSet<String>,
    /// Which app each process belongs to.
    known: HashMap<u32, Option<String>>,
    one_app: Option<route::OneApp>,
    everything: Option<route::Everything>,
    own: HashMap<String, Option<String>>,
    /// Apps just sent somewhere, and when to look whether they went.
    moved: HashMap<String, (Option<String>, Instant)>,
    stayed: Vec<String>,
}

unsafe fn run(tell: Sender<Msg>, inbox: Receiver<Msg>, log: &Log, only: Option<Vec<u32>>, changed: &mut dyn FnMut(Now)) -> Result<()> {
    unsafe {
        let list: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let told: IMMNotificationClient = watch::Outputs(tell.clone()).into();
        list.RegisterEndpointNotificationCallback(&told)?;
        let mut work = Work {
            tell,
            ours: own_mark(),
            list,
            only,
            streams: vec![],
            places: vec![],
            output: None,
            listed: vec![],
            heard: HashSet::new(),
            known: HashMap::new(),
            one_app: None,
            everything: None,
            own: HashMap::new(),
            moved: HashMap::new(),
            stayed: vec![],
        };
        work.read_list(log);
        // The sliders first. Asking about the choice of output takes a moment longer.
        let mut last = work.now(None);
        changed(last.clone());
        work.one_app = route::OneApp::find().inspect_err(|e| log(&format!("FAILED volume: can't choose where one app plays: {e}"))).ok();
        if let Some(output) = &work.output {
            work.everything = route::Everything::find(output).inspect_err(|e| log(&format!("FAILED volume: can't choose where everything plays: {e}"))).ok();
        }
        work.read_own();
        let mut wrong = None;
        // A rejected edit can leave every displayed value unchanged. Answer the optimistic controls anyway.
        let mut answer = false;
        loop {
            let now = work.now(wrong.take());
            if answer || now != last {
                last = now.clone();
                changed(now);
            }
            let due = work.moved.values().map(|(_, at)| *at).min();
            let first = match due {
                None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(at) => inbox.recv_timeout(at.saturating_duration_since(Instant::now())),
            };
            let first = match first {
                Ok(msg) => Some(msg),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            work.see_who_stayed(log);
            // One look answers everything that's waiting. A drag sends many, and only its last place matters.
            let (mut again, mut stop) = (false, false);
            let mut asks: Vec<Ask> = vec![];
            for msg in first.into_iter().chain(inbox.try_iter()) {
                match msg {
                    Msg::Stop => stop = true,
                    Msg::List => again = true,
                    Msg::Levels => {}
                    Msg::Do(ask) => {
                        let same_slider = match (&ask, asks.last()) {
                            (Ask::Volume(app, _), Some(Ask::Volume(before, _))) => app == before,
                            (Ask::OutputVolume(id, _), Some(Ask::OutputVolume(before, _))) => id == before,
                            _ => false,
                        };
                        if same_slider {
                            asks.pop();
                        }
                        asks.push(ask);
                    }
                }
            }
            answer = asks.iter().any(|ask| matches!(ask, Ask::Volume(..) | Ask::Mute(..) | Ask::OutputVolume(..) | Ask::OutputHeard(_)));
            for ask in asks {
                if let Err((why, e)) = work.carry_out(&ask) {
                    log(&format!("FAILED volume, {}: {e}", ask.kind()));
                    wrong = Some(why);
                }
                again |= matches!(ask, Ask::MoveApp(..) | Ask::MoveAll(_));
            }
            if stop {
                break;
            }
            if again {
                work.read_list(log);
                work.read_own();
            }
        }
        let _ = work.list.UnregisterEndpointNotificationCallback(&told);
        Ok(())
    }
}

impl Ask {
    /// For the log, which never says which app.
    fn kind(&self) -> &'static str {
        match self {
            Ask::Volume(..) => "changing a volume",
            Ask::Mute(..) => "muting",
            Ask::OutputVolume(..) => "changing an output's volume",
            Ask::OutputHeard(_) => "unmuting an output",
            Ask::MoveApp(..) => "moving an app",
            Ask::MoveAll(_) => "moving everything",
        }
    }
}

impl Work {
    /// Make the list of outputs and streams again. An output that can't be read is left out, and the rest still show.
    unsafe fn read_list(&mut self, log: &Log) {
        unsafe {
            // The old ones first, so nothing is heard twice.
            self.streams.clear();
            self.places.clear();
            self.output = self.list.GetDefaultAudioEndpoint(eRender, eMultimedia).and_then(|d| Ok(taken(d.GetId()?))).ok();
            let mut found = vec![];
            if let Ok(all) = self.list.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) {
                for i in 0..all.GetCount().unwrap_or(0) {
                    let Ok(device) = all.Item(i) else { continue };
                    match self.read_place(&device) {
                        Ok(one) => found.push(one),
                        // One that was unplugged this moment. Windows says so next, and then the list is made again.
                        Err(e) => log(&format!("FAILED volume: an output can't be read: {e}")),
                    }
                }
            }
            // Two with the same name need telling apart, by what they're plugged into.
            let names: Vec<String> = found.iter().map(|(p, _)| p.output.name.clone()).collect();
            for (place, by) in &mut found {
                if names.iter().filter(|n| **n == place.output.name).count() > 1 && !by.is_empty() {
                    place.output.name = format!("{}, {by}", place.output.name);
                }
            }
            self.places = found.into_iter().map(|(p, _)| p).collect();
            for i in 0..self.places.len() {
                let _ = self.read_streams(i);
            }
        }
    }

    unsafe fn read_place(&self, device: &IMMDevice) -> Result<(Place, String)> {
        unsafe {
            let id = taken(device.GetId()?);
            let about = device.OpenPropertyStore(STGM_READ)?;
            let name = name_of(&about);
            let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
            let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            let volume_told: IAudioEndpointVolumeCallback = watch::Level(self.tell.clone(), self.ours).into();
            volume.RegisterControlChangeNotify(&volume_told)?;
            let session_told: IAudioSessionNotification = watch::Sessions(self.tell.clone()).into();
            manager.RegisterSessionNotification(&session_told)?;
            let by = text(&about, &PKEY_DeviceInterface_FriendlyName).unwrap_or_default();
            Ok((Place { output: Output { id, name, level: None }, manager, volume, volume_told, session_told }, by))
        }
    }

    unsafe fn read_streams(&mut self, place: usize) -> Result<()> {
        unsafe {
            // Windows only starts telling about new ones once this has been asked for.
            let all = self.places[place].manager.GetSessionEnumerator()?;
            for i in 0..all.GetCount()? {
                let Ok(control) = all.GetSession(i).and_then(|c| c.cast::<IAudioSessionControl2>()) else { continue };
                // An app that shares one stream between processes gives the first one, with a note that says so.
                let process = control.GetProcessId().unwrap_or(0);
                if self.only.as_ref().is_some_and(|only| !only.contains(&process)) {
                    continue;
                }
                let key = if control.IsSystemSoundsSession() == S_OK {
                    WINDOWS.to_string()
                } else {
                    match self.known.entry(process).or_insert_with(|| program::app_of(process)) {
                        Some(path) => path.to_lowercase(),
                        // It has quit, and Windows hasn't caught up.
                        None => continue,
                    }
                };
                let volume: ISimpleAudioVolume = control.cast()?;
                let told: IAudioSessionEvents = watch::Stream(self.tell.clone(), self.ours).into();
                control.RegisterAudioSessionNotification(&told)?;
                self.streams.push(Stream { key, process, on: self.places[place].output.id.clone(), control, volume, told });
            }
            Ok(())
        }
    }

    /// Which output he picked for each app, as Windows remembers it.
    unsafe fn read_own(&mut self) {
        let Some(route) = &self.one_app else { return };
        let mut own = HashMap::new();
        for s in self.streams.iter().filter(|s| s.key != WINDOWS) {
            if !own.contains_key(&s.key) {
                own.insert(s.key.clone(), route.read(s.process).ok().flatten());
            }
        }
        self.own = own;
    }

    unsafe fn now(&mut self, wrong: Option<String>) -> Now {
        unsafe {
            // Sample each state once. An unreadable stream may still be playing.
            let streams: Vec<_> = self.streams.iter().map(|s| (s, s.control.GetState().ok())).collect();
            let mut missing = streams.iter().any(|(_, state)| state.is_none());
            self.heard.extend(streams.iter().filter(|(_, state)| *state == Some(AudioSessionStateActive)).map(|(s, _)| s.key.clone()));
            let mut new: Vec<(String, String, Option<String>)> = vec![];
            for &(s, state) in &streams {
                if state.is_none_or(|state| state == AudioSessionStateExpired) { continue; }
                if self.listed.iter().chain(&new).any(|(key, ..)| *key == s.key) {
                    continue;
                }
                let path = self.known.get(&s.process).cloned().flatten().filter(|_| s.key != WINDOWS);
                let name = path.as_deref().map_or_else(|| "Windows sounds".into(), program::name_of);
                new.push((s.key.clone(), name, path));
            }
            new.sort_by_key(|(key, name, _)| (!self.heard.contains(key), name.to_lowercase()));
            self.listed.extend(new);

            let apps = self.listed.iter().filter_map(|(key, name, path)| {
                let mine = streams.iter().copied().filter(|(s, state)| s.key == *key && *state != Some(AudioSessionStateExpired));
                // What it's playing says more than what it isn't.
                let playing = mine.clone().any(|(_, state)| state == Some(AudioSessionStateActive));
                let mut first = None;
                let (mut volume, mut muted) = (0.0f32, true);
                for (s, state) in mine {
                    let state = state?;
                    if playing && state != AudioSessionStateActive { continue; }
                    let (Ok(level), Ok(mute)) = (s.volume.GetMasterVolume(), s.volume.GetMute()) else {
                        missing = true;
                        return None;
                    };
                    first.get_or_insert(s);
                    volume = volume.max(level);
                    muted &= mute.as_bool();
                }
                Some(App {
                    key: key.clone(),
                    name: name.clone(),
                    program: path.clone(),
                    volume,
                    muted,
                    on: first?.on.clone(),
                    own: self.own.get(key).cloned().flatten(),
                    stayed: self.stayed.contains(key),
                    playing,
                    heard: self.heard.contains(key),
                })
            });
            let apps = apps.collect();
            let (output, volume, muted) = self.main().and_then(|p| {
                let (volume, muted) = p.level()?;
                Some((Some(p.output.id.clone()), volume, muted))
            }).unwrap_or_default();
            missing |= self.output.is_some() && output.is_none();
            Now {
                outputs: self.places.iter().map(|p| Output { level: p.level(), ..p.output.clone() }).collect(),
                output,
                volume,
                muted,
                apps,
                can_move_app: self.one_app.is_some(),
                can_move_all: self.everything.is_some(),
                wrong: wrong.or_else(|| missing.then(|| "Windows couldn't read some sound levels.".into())),
            }
        }
    }

    fn main(&self) -> Option<&Place> {
        self.places.iter().find(|p| Some(&p.output.id) == self.output.as_ref())
    }

    /// The error is what to tell him, and what Windows said.
    unsafe fn carry_out(&mut self, ask: &Ask) -> std::result::Result<(), (String, windows::core::Error)> {
        let gone = |why: &str| (why.to_string(), windows::core::Error::from_hresult(NOT_THERE));
        if self.only.is_some() && matches!(ask, Ask::Volume(None, _) | Ask::Mute(None, _) | Ask::OutputVolume(..) | Ask::OutputHeard(_) | Ask::MoveAll(_)) {
            return Err(gone("A test can't change the sound of the whole PC."));
        }
        unsafe {
            match ask {
                Ask::Volume(None, to) => {
                    let place = self.main().ok_or_else(|| gone("No audio output found."))?;
                    place.volume.SetMasterVolumeLevelScalar(to.clamp(0.0, 1.0), &self.ours).map_err(|e| ("Windows didn't change the volume.".into(), e))
                }
                Ask::Mute(None, on) => {
                    let place = self.main().ok_or_else(|| gone("No audio output found."))?;
                    place.volume.SetMute(*on, &self.ours).map_err(|e| {
                        (format!("Couldn't {} {}.", if *on { "mute" } else { "unmute" }, place.output.name), e)
                    })
                }
                Ask::OutputVolume(id, to) => {
                    let place = self.places.iter().find(|p| p.output.id == *id).ok_or_else(|| gone("That output is no longer available."))?;
                    place.volume.SetMasterVolumeLevelScalar(to.clamp(0.0, 1.0), &self.ours).map_err(|e| ("Windows didn't change the volume.".into(), e))
                }
                Ask::OutputHeard(id) => {
                    let place = self.places.iter().find(|p| p.output.id == *id).ok_or_else(|| gone("That output is no longer available."))?;
                    place.volume.SetMute(false, &self.ours).map_err(|e| (format!("Couldn't unmute {}.", place.output.name), e))
                }
                Ask::Volume(Some(app), to) => self.each(app, |s| s.volume.SetMasterVolume(to.clamp(0.0, 1.0), &self.ours))
                    .map_err(|e| ("Couldn't change the volume for all of this app's audio.".into(), e)),
                Ask::Mute(Some(app), on) => self.each(app, |s| s.volume.SetMute(*on, &self.ours))
                    .map_err(|e| (if *on { "Couldn't mute all of this app's audio." } else { "Couldn't unmute all of this app's audio." }.into(), e)),
                Ask::MoveApp(app, output) => {
                    if output.as_ref().is_some_and(|id| !self.places.iter().any(|p| p.output.id == *id)) {
                        return Err(gone("That output is no longer available."));
                    }
                    let Some(route) = &self.one_app else { return Err(gone("Windows couldn't switch outputs. Try Windows sound settings.")) };
                    let mut processes: Vec<u32> = self.streams.iter().filter(|s| s.key == *app).map(|s| s.process).collect();
                    processes.sort_unstable();
                    processes.dedup();
                    // One that has quit has nothing to move.
                    processes.retain(|p| program::path_of(*p).is_some());
                    let done: Result<()> = processes.iter().try_for_each(|p| route.choose(*p, output.as_deref()));
                    self.stayed.retain(|key| key != app);
                    match done {
                        Ok(()) => {
                            self.moved.insert(app.clone(), (output.clone(), Instant::now() + FOLLOW));
                            Ok(())
                        }
                        Err(e) => {
                            self.one_app = None;
                            Err(("Windows couldn't switch outputs. Try Windows sound settings.".into(), e))
                        }
                    }
                }
                Ask::MoveAll(output) => {
                    let Some(route) = &self.everything else { return Err(gone("Windows couldn't switch outputs. Try Windows sound settings.")) };
                    let done = route.choose(output).and_then(|_| {
                        let now = taken(self.list.GetDefaultAudioEndpoint(eRender, eMultimedia)?.GetId()?);
                        if now == *output { Ok(()) } else { Err(windows::Win32::Foundation::E_FAIL.into()) }
                    });
                    done.map_err(|e| {
                        self.everything = None;
                        ("Windows couldn't switch outputs. Try Windows sound settings.".into(), e)
                    })
                }
            }
        }
    }

    unsafe fn each(&self, app: &str, what: impl Fn(&Stream) -> Result<()>) -> Result<()> {
        // Try all of them. Ignore a refusal only if the session really ended.
        let mut result = Ok(());
        for s in self.streams.iter().filter(|s| s.key == app) {
            if let Err(e) = what(s)
                && result.is_ok()
                && unsafe { s.control.GetState() }.ok() != Some(AudioSessionStateExpired)
            {
                result = Err(e);
            }
        }
        result
    }

    /// Whether the apps he moved really went.
    unsafe fn see_who_stayed(&mut self, log: &Log) {
        let due: Vec<String> = self.moved.iter().filter(|(_, (_, at))| *at <= Instant::now()).map(|(key, _)| key.clone()).collect();
        for key in due {
            let Some((to, _)) = self.moved.remove(&key) else { continue };
            let to = to.or_else(|| self.output.clone());
            let playing = self.streams.iter().filter(|s| s.key == key && unsafe { s.control.GetState() } == Ok(AudioSessionStateActive));
            let on: Vec<&String> = playing.map(|s| &s.on).collect();
            if !on.is_empty() && !on.iter().any(|on| Some(*on) == to.as_ref()) {
                log("An app was sent to another output and stayed where it was. It may have an output setting of its own.");
                self.stayed.push(key);
            }
        }
    }
}

/// Text that Windows handed over, copied and given back.
unsafe fn taken(text: PWSTR) -> String {
    unsafe {
        let own = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0 as *const c_void));
        own
    }
}

unsafe fn text(about: &IPropertyStore, what: &PROPERTYKEY) -> Option<String> {
    unsafe {
        let mut value = about.GetValue(what).ok()?;
        let text = PropVariantToStringAlloc(&value).ok().map(|t| taken(t));
        let _ = PropVariantClear(&mut value);
        text.filter(|t| !t.is_empty())
    }
}

unsafe fn number(about: &IPropertyStore, what: &PROPERTYKEY) -> Option<u32> {
    unsafe { PropVariantToUInt32(&about.GetValue(what).ok()?).ok() }
}

unsafe fn name_of(about: &IPropertyStore) -> String {
    unsafe {
        let name = text(about, &PKEY_Device_DeviceDesc).unwrap_or_else(|| "Speakers".into());
        match number(about, &PKEY_AudioEndpoint_FormFactor).map(|n| EndpointFormFactor(n as i32)) {
            Some(form) if form == DigitalAudioDisplayDevice => format!("Monitor, {name}"),
            Some(form) if form == SPDIF => "Digital output".into(),
            _ => name,
        }
    }
}

/// The one after this in the list, and after the last comes the first. None when there's nothing else to switch to.
fn after<'a>(all: &'a [(String, String)], now: Option<&str>) -> Option<&'a (String, String)> {
    let at = all.iter().position(|(id, _)| Some(id.as_str()) == now);
    let next = all.get(at.map_or(0, |at| (at + 1) % all.len().max(1)))?;
    (Some(next.0.as_str()) != now).then_some(next)
}

/// Send everything to the next output, in Windows' own order, for the shortcut. The answer is that output's name. Err says why
/// not, in words for the screen. It can take a moment, so not on a thread that draws.
pub fn next_output() -> std::result::Result<String, String> {
    #[cfg(not(feature = "released"))]
    if crate::only_looking() {
        let now = fixture::initial(true);
        let all: Vec<_> = now.outputs.iter().map(|o| (o.id.clone(), o.name.clone())).collect();
        return after(&all, now.output.as_deref()).map(|(_, name)| name.clone()).ok_or_else(|| ONLY_ONE.into());
    }
    let work = || unsafe {
        let list: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let found = list.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let mut all = vec![];
        for i in 0..found.GetCount()? {
            // One that was unplugged this moment is only left out.
            let one = found.Item(i).and_then(|d| Ok((taken(d.GetId()?), name_of(&d.OpenPropertyStore(STGM_READ)?))));
            all.extend(one);
        }
        let now = || list.GetDefaultAudioEndpoint(eRender, eMultimedia).and_then(|d| Ok(taken(d.GetId()?)));
        let Some((id, name)) = after(&all, now().ok().as_deref()) else { return Ok(None) };
        route::Everything::find(id)?.choose(id)?;
        if now()? == *id { Ok(Some(name.clone())) } else { Err(windows::Win32::Foundation::E_FAIL.into()) }
    };
    let done: Result<Option<String>> = unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED);
        let done = work();
        if com.is_ok() {
            CoUninitialize();
        }
        done
    };
    match done {
        Ok(Some(name)) => Ok(name),
        Ok(None) => Err(ONLY_ONE.into()),
        Err(_) => Err("Windows didn't switch the sound".into()),
    }
}

const ONLY_ONE: &str = "There's no other sound output";

/// Whether each part Windows could take away still works, for the self-check. Reads only.
pub fn check() -> Vec<crate::Line> {
    #[cfg(not(feature = "released"))]
    if crate::only_looking() {
        let now = fixture::initial(true);
        return vec![("Outputs, and the apps on them", Ok(format!("{} fixture outputs, {} fixture apps", now.outputs.len(), now.apps.len())))];
    }
    thread::spawn(|| unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED);
        let list = || -> Result<(u32, Option<(String, i32)>)> {
            let list: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let outputs = list.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?.GetCount()?;
            let device = match list.GetDefaultAudioEndpoint(eRender, eMultimedia) {
                // Nothing plugged in is no fault of Windows'.
                Err(e) if e.code() == NOT_THERE => return Ok((outputs, None)),
                device => device?,
            };
            let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
            Ok((outputs, Some((taken(device.GetId()?), manager.GetSessionEnumerator()?.GetCount()?))))
        };
        let why = |e: windows::core::Error| e.to_string();
        let found = list();
        let everything = match &found {
            Ok((_, Some((id, _)))) => route::Everything::find(id).map(|_| "it answers".into()).map_err(why),
            _ => Ok("not tried, because nothing is plugged in".into()),
        };
        let lines = vec![
            ("Outputs, and the apps on them", found.map(|(n, main)| format!("{n} outputs, {} apps on the main one", main.map_or(0, |m| m.1))).map_err(why)),
            ("Choosing where one app plays (undocumented)", route::OneApp::find().map(|_| "it answers".into()).map_err(why)),
            ("Choosing where everything plays (undocumented)", everything),
        ];
        if com.is_ok() {
            CoUninitialize();
        }
        lines
    })
    .join()
    .unwrap_or_else(|_| vec![("Volume", Err("the check itself stopped".into()))])
}
