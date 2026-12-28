//! Windows' side: the microphones, who has them open, and their mute. Everything here is documented by Microsoft. Nothing
//! here can open a microphone: there's no IAudioClient in this crate, and a test checks that.
//!
//! Three things come from open source, both MIT, rewritten here (see THIRD-PARTY.md): taking the session that Windows
//! hands over, and hearing about changes before reading the state (OpenWhispr's mic listener), and trying a write again
//! with a fresh handle (itsnateai/MicMute).

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;

use windows::Win32::Devices::FunctionDiscovery::{PKEY_Device_DeviceDesc, PKEY_Device_EnumeratorName, PKEY_DeviceInterface_FriendlyName};
use windows::Win32::Foundation::{PROPERTYKEY, S_OK};
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, STGM_READ};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::core::{BOOL, GUID, Interface, PCWSTR, PWSTR, Ref, Result, implement};

use crate::keep::{Devices, Use};
use crate::record::Record;
use crate::who::{self, Who};
use crate::{Link, Mic, Msg};

/// Sent along with our own changes, so hearing about them again doesn't look like someone else's.
const OURS: GUID = GUID::from_u128(0x3f1b6c52_9d0e_4b7a_a6c4_71e02d8b95fa);

pub fn with_com(work: impl FnOnce()) {
    unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED);
        work();
        if com.is_ok() {
            CoUninitialize();
        }
    }
}

/// A session on its way from Windows' thread to ours.
pub struct Given(IAudioSessionControl);
// Both threads are in the multithreaded apartment, where any thread may use it.
unsafe impl Send for Given {}

struct One {
    mic: Mic,
    volume: IAudioEndpointVolume,
    volume_told: IAudioEndpointVolumeCallback,
    manager: IAudioSessionManager2,
    session_told: IAudioSessionNotification,
}

impl Drop for One {
    fn drop(&mut self) {
        unsafe {
            let _ = self.volume.UnregisterControlChangeNotify(&self.volume_told);
            let _ = self.manager.UnregisterSessionNotification(&self.session_told);
        }
    }
}

struct Session {
    /// Windows' own name for it, which no other session gets.
    id: String,
    mic: String,
    /// None once the program has quit.
    who: Option<Who>,
    shared: bool,
    control: IAudioSessionControl2,
    told: IAudioSessionEvents,
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe {
            let _ = self.control.UnregisterAudioSessionNotification(&self.told);
        }
    }
}

pub struct Real {
    tell: Sender<Msg>,
    list: Option<(IMMDeviceEnumerator, IMMNotificationClient)>,
    // In this order, so the sessions are let go of before their microphones.
    sessions: Vec<Session>,
    mics: Vec<One>,
}

impl Real {
    pub fn new(tell: Sender<Msg>) -> Real {
        Real { tell, list: None, sessions: vec![], mics: vec![] }
    }

    unsafe fn list(&mut self) -> Result<IMMDeviceEnumerator> {
        if let Some((list, _)) = &self.list {
            return Ok(list.clone());
        }
        unsafe {
            let list: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let told: IMMNotificationClient = Plugs(self.tell.clone()).into();
            list.RegisterEndpointNotificationCallback(&told)?;
            self.list = Some((list.clone(), told));
            Ok(list)
        }
    }

    fn let_go(&mut self) {
        self.sessions.clear();
        self.mics.clear();
        if let Some((list, told)) = self.list.take() {
            let _ = unsafe { list.UnregisterEndpointNotificationCallback(&told) };
        }
    }

    unsafe fn read_all(&mut self) -> Result<usize> {
        unsafe {
            let all = self.list()?.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
            let (mut there, mut unread) = (vec![], 0);
            for i in 0..all.GetCount()? {
                let device = all.Item(i)?;
                let id = taken(device.GetId()?);
                let known = self.mics.iter().any(|m| m.mic.id == id && m.volume.GetMute().is_ok());
                if !known {
                    // New, or an old handle that has died. An unplugged one's handle can go on answering, so what's
                    // plugged in is always asked of the list.
                    self.sessions.retain(|s| s.mic != id);
                    self.mics.retain(|m| m.mic.id != id);
                    match open(&device, &id, &self.tell) {
                        Ok(one) => self.mics.push(one),
                        Err(_) => unread += 1,
                    }
                }
                there.push(id);
            }
            self.sessions.retain(|s| there.contains(&s.mic));
            self.mics.retain(|m| there.contains(&m.mic.id));
            Ok(unread)
        }
    }

    unsafe fn add(&mut self, mic: &str, control: IAudioSessionControl, names: &mut Names) -> Result<()> {
        unsafe {
            let control: IAudioSessionControl2 = control.cast()?;
            let id = taken(control.GetSessionInstanceIdentifier()?);
            if self.sessions.iter().any(|s| s.id == id) || !self.mics.iter().any(|m| m.mic.id == mic) {
                return Ok(());
            }
            // Windows keeps a place for its own sounds on every device, microphones too. It's nobody, unless it's running.
            let own = control.IsSystemSoundsSession() == S_OK;
            let mut process = 0;
            // Asked directly, because the answer has a second meaning: several programs share it, and this is only the first.
            let answer = (Interface::vtable(&control).GetProcessId)(Interface::as_raw(&control), &mut process);
            answer.ok()?;
            let told: IAudioSessionEvents = Changes(self.tell.clone()).into();
            // Before its state is read, so a change in between isn't lost.
            control.RegisterAudioSessionNotification(&told)?;
            self.sessions.push(Session { id, mic: mic.to_string(), who: if own { None } else { names.of(process) }, shared: !own && answer != S_OK, control, told });
            Ok(())
        }
    }
}

impl Drop for Real {
    fn drop(&mut self) {
        self.let_go();
    }
}

/// Looks each process up once, and only makes the list of processes when there's someone to look up.
#[derive(Default)]
struct Names(Option<HashMap<u32, who::Process>>, HashMap<u32, Option<Who>>);

impl Names {
    fn of(&mut self, id: u32) -> Option<Who> {
        let running = self.0.get_or_insert_with(who::processes);
        self.1.entry(id).or_insert_with(|| who::who(id, running, &who::about)).clone()
    }
}

impl Devices for Real {
    fn find_mics(&mut self) -> std::result::Result<usize, String> {
        unsafe { self.read_all() }.map_err(|e| {
            // The sound service may have been restarted, and nothing from before it works after.
            self.let_go();
            e.to_string()
        })
    }

    fn find_uses(&mut self) -> std::result::Result<(), String> {
        let mut names = Names::default();
        // The ones whose program has quit are never coming back.
        self.sessions.retain(|s| unsafe { s.control.GetState() } != Ok(AudioSessionStateExpired) || s.who.is_some());
        let list = || -> Result<Vec<(String, IAudioSessionControl)>> {
            let mut found = vec![];
            for one in &self.mics {
                unsafe {
                    // Windows only starts telling about new ones once this has been asked for.
                    let all = one.manager.GetSessionEnumerator()?;
                    for i in 0..all.GetCount()? {
                        found.push((one.mic.id.clone(), all.GetSession(i)?));
                    }
                }
            }
            Ok(found)
        };
        let found = list();
        let mut done = Ok(());
        for (mic, control) in found.map_err(|e| e.to_string())? {
            if let Err(e) = unsafe { self.add(&mic, control, &mut names) } {
                done = Err(e.to_string());
            }
        }
        done
    }

    fn opened(&mut self, mic: &str, session: Given) -> std::result::Result<(), String> {
        unsafe { self.add(mic, session.0, &mut Names::default()) }.map_err(|e| e.to_string())
    }

    fn mics(&self) -> Vec<Mic> {
        self.mics.iter().map(|m| Mic { muted: unsafe { m.volume.GetMute() }.ok().map(|m| m.as_bool()), ..m.mic.clone() }).collect()
    }

    fn uses(&self) -> Vec<Use> {
        let each = self.sessions.iter().filter_map(|s| {
            let state = unsafe { s.control.GetState() }.unwrap_or(AudioSessionStateExpired);
            let listening = state == AudioSessionStateActive;
            if state == AudioSessionStateExpired {
                return None;
            }
            // Listening without a name still has to show. One that only had it open, and has quit, doesn't.
            let who = s.who.clone().or_else(|| listening.then(|| Who { key: s.id.clone(), name: "A program Windows won't name".into(), program: None }))?;
            Some(Use { who, mic: s.mic.clone(), listening, shared: s.shared })
        });
        each.collect()
    }

    fn set_mute(&mut self, mic: &str, on: bool) -> std::result::Result<(), String> {
        let write = |one: &One| unsafe {
            one.volume.SetMute(on, &OURS)?;
            // Some drivers say yes and do nothing.
            Ok::<bool, windows::core::Error>(one.volume.GetMute()?.as_bool() == on)
        };
        let at = self.mics.iter().position(|m| m.mic.id == mic).ok_or("it was just unplugged")?;
        if let Ok(true) = write(&self.mics[at]) {
            return Ok(());
        }
        // The handle may have died, so once more with a new one.
        unsafe {
            let fresh = self.list().and_then(|list| list.GetDevice(&windows::core::HSTRING::from(mic))).and_then(|device| open(&device, mic, &self.tell)).map_err(|e| e.to_string())?;
            self.sessions.retain(|s| s.mic != mic);
            self.mics[at] = fresh;
        }
        let _ = self.tell.send(Msg::Look);
        match write(&self.mics[at]) {
            Ok(true) => Ok(()),
            Ok(false) => Err("Windows took it, and nothing changed".into()),
            Err(e) => Err(e.to_string()),
        }
    }

    fn running(&self, record: &Record) -> Vec<Who> {
        let running = who::processes();
        let mut found: Vec<Who> = vec![];
        for (id, _) in running.iter().filter(|(_, p)| record.knows(&p.file)) {
            // Most apps are several processes with the same file, so each file is only looked into once.
            let Some(path) = desk_tools::program::path_of(*id).filter(|p| !who::in_windows(p)) else { continue };
            if found.iter().any(|w| w.key == path.to_lowercase()) {
                continue;
            }
            if let Some(who) = who::who(*id, &running, &who::about)
                && !found.iter().any(|w| w.key == who.key)
            {
                found.push(who);
            }
        }
        found.sort_by(|a, b| a.key.cmp(&b.key));
        found
    }
}

unsafe fn open(device: &IMMDevice, id: &str, tell: &Sender<Msg>) -> Result<One> {
    unsafe {
        let about = device.OpenPropertyStore(STGM_READ)?;
        let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
        let muted = volume.GetMute()?.as_bool();
        let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
        let volume_told: IAudioEndpointVolumeCallback = Level { tell: tell.clone(), mic: id.to_string(), muted: AtomicBool::new(muted) }.into();
        let session_told: IAudioSessionNotification = Sessions { tell: tell.clone(), mic: id.to_string() }.into();
        volume.RegisterControlChangeNotify(&volume_told)?;
        if let Err(e) = manager.RegisterSessionNotification(&session_told) {
            let _ = volume.UnregisterControlChangeNotify(&volume_told);
            return Err(e);
        }
        let mic = Mic {
            id: id.to_string(),
            name: text(&about, &PKEY_Device_DeviceDesc).unwrap_or_else(|| "Microphone".into()),
            by: text(&about, &PKEY_DeviceInterface_FriendlyName).unwrap_or_default(),
            link: link(&text(&about, &PKEY_Device_EnumeratorName).unwrap_or_default()),
            muted: Some(muted),
            mutes_itself: volume.QueryHardwareSupport().ok().map(|has| has & ENDPOINT_HARDWARE_SUPPORT_MUTE != 0),
            undone: None,
        };
        Ok(One { mic, volume, volume_told, manager, session_told })
    }
}

/// Every session as Windows gives it, for finding out what an odd one is. Reads only.
pub fn raw() -> Vec<String> {
    if let Some(made) = crate::fixture() {
        return made.get().uses.iter().map(|u| {
            let state = if u.listening { "Listening" } else { "Open" };
            format!("{} state {state} shared {} fixture mic {}", u.who.name, u.shared, u.mic)
        }).collect();
    }
    let mut lines = vec![];
    with_com(|| {
        let (tell, _inbox) = std::sync::mpsc::channel();
        let mut real = Real::new(tell);
        let _ = real.find_mics();
        let _ = real.find_uses();
        for s in &real.sessions {
            let label = unsafe { s.control.GetDisplayName() }.map(|t| unsafe { taken(t) });
            lines.push(format!("{:?} state {:?} shared {} label {label:?} id {}", s.who.as_ref().map(|w| &w.name), unsafe { s.control.GetState() }, s.shared, s.id));
        }
    });
    lines
}

/// Windows' name for the part that found the device.
fn link(by: &str) -> Link {
    let by = by.to_uppercase();
    match by.as_str() {
        "HDAUDIO" | "INTELAUDIO" => Link::BuiltIn,
        "USB" => Link::Usb,
        "ROOT" | "SWD" => Link::Program,
        _ if by.starts_with("BTH") => Link::Bluetooth,
        _ => Link::Other,
    }
}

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

/// Whether any capture session is active. An unread endpoint or session makes the result unknown.
pub fn listening() -> std::result::Result<bool, String> {
    if let Some(made) = crate::fixture() {
        return Ok(made.get().uses.iter().any(|u| u.listening));
    }
    let mut result = Ok(false);
    with_com(|| {
        result = (|| {
            let (tell, _inbox) = std::sync::mpsc::channel();
            let mut real = Real::new(tell);
            let unread = real.find_mics()?;
            if unread != 0 { return Err(format!("{unread} microphone endpoints can't be read")); }
            real.find_uses()?;
            let mut active = false;
            for session in &real.sessions {
                // SAFETY: the sound session was enumerated on this thread and stays live for this query.
                let state = unsafe { session.control.GetState() }.map_err(|e| e.to_string())?;
                active |= state == AudioSessionStateActive;
            }
            Ok(active)
        })();
    });
    result
}

/// Whether the parts Windows could take away still answer, for the self-check. Reads only.
pub fn check() -> Vec<crate::Line> {
    if let Some(made) = crate::fixture() {
        let now = made.now();
        return vec![
            ("Microphones, and whether each is muted", Ok(format!("{} fixture microphone", now.mics.len()))),
            ("Which apps have one open", Ok(format!("{} fixture apps", now.apps.iter().filter(|a| a.state != crate::State::Closed).count()))),
        ];
    }
    let mut lines = vec![];
    with_com(|| {
        let (tell, _inbox) = std::sync::mpsc::channel();
        let mut real = Real::new(tell);
        let mics = real.find_mics();
        lines.push(("Microphones, and whether each is muted", match mics {
            Ok(0) => Ok(format!("{} found", real.mics.len())),
            Ok(n) => Err(format!("{n} can't be read")),
            Err(e) => Err(e),
        }));
        lines.push(("Which apps have one open", real.find_uses().map(|_| format!("{} found", real.uses().len()))));
    });
    lines
}

#[cfg(all(test, not(feature = "released")))]
#[test]
fn fixture_diagnostics_and_watcher_use_made_up_capture() {
    use std::time::Duration;

    if !crate::fixture_mode() {
        return;
    }
    assert_eq!(check().into_iter().map(|(_, line)| line.unwrap()).collect::<Vec<_>>(),
        ["1 fixture microphone", "2 fixture apps"]);
    assert_eq!(listening(), Ok(true));
    let raw = raw();
    assert_eq!(raw.len(), 2);
    assert!(raw.iter().all(|line| line.contains("fixture mic a")));

    let (tell, hear) = std::sync::mpsc::channel();
    let log = std::sync::Arc::new(|_: &str| {});
    let mics = crate::Mics::start(log, std::path::PathBuf::new(), false, move |now| {
        let _ = tell.send(now);
    });
    let next = || hear.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(next().mics[0].id, "a");
    mics.mute_all(true);
    let now = next();
    assert!(now.mute_all && now.all_muted());
}

// What Windows calls when something changes. Each only passes the news on, because they mustn't wait or call back.

fn send(to: &Sender<Msg>, what: Msg) -> Result<()> {
    let _ = to.send(what);
    Ok(())
}

/// Something was plugged in, removed, or switched on or off in Settings.
#[implement(IMMNotificationClient)]
struct Plugs(Sender<Msg>);

impl IMMNotificationClient_Impl for Plugs_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        send(&self.0, Msg::Look)
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        send(&self.0, Msg::Look)
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        send(&self.0, Msg::Look)
    }
    fn OnDefaultDeviceChanged(&self, _: EDataFlow, _: ERole, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

/// One microphone's level and mute. Call apps change the level many times a second, so only the mute is passed on.
#[implement(IAudioEndpointVolumeCallback)]
struct Level {
    tell: Sender<Msg>,
    mic: String,
    muted: AtomicBool,
}

impl IAudioEndpointVolumeCallback_Impl for Level_Impl {
    fn OnNotify(&self, about: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        let Some(about) = (unsafe { about.as_ref() }) else { return Ok(()) };
        let on = about.bMuted.as_bool();
        if self.muted.swap(on, Ordering::AcqRel) == on {
            return Ok(());
        }
        send(&self.tell, Msg::Mute { mic: self.mic.clone(), on, ours: about.guidEventContext == OURS })
    }
}

#[implement(IAudioSessionNotification)]
struct Sessions {
    tell: Sender<Msg>,
    mic: String,
}

impl IAudioSessionNotification_Impl for Sessions_Impl {
    fn OnSessionCreated(&self, new: Ref<IAudioSessionControl>) -> Result<()> {
        match new.as_ref() {
            Some(new) => send(&self.tell, Msg::Opened { mic: self.mic.clone(), session: Given(new.clone()) }),
            None => send(&self.tell, Msg::Look),
        }
    }
}

#[implement(IAudioSessionEvents)]
struct Changes(Sender<Msg>);

impl IAudioSessionEvents_Impl for Changes_Impl {
    fn OnDisplayNameChanged(&self, _: &PCWSTR, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnIconPathChanged(&self, _: &PCWSTR, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnSimpleVolumeChanged(&self, _: f32, _: BOOL, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnChannelVolumeChanged(&self, _: u32, _: *const f32, _: u32, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnGroupingParamChanged(&self, _: *const GUID, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnStateChanged(&self, _: AudioSessionState) -> Result<()> {
        send(&self.0, Msg::State)
    }
    fn OnSessionDisconnected(&self, _: AudioSessionDisconnectReason) -> Result<()> {
        send(&self.0, Msg::Look)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use super::*;

    /// No microphone is touched here. This calls what Windows would call, through the same table of calls.
    #[test]
    fn only_a_real_change_of_mute_wakes_it() {
        let (tell, heard) = channel();
        let told: IAudioEndpointVolumeCallback = Level { tell, mic: "a".into(), muted: AtomicBool::new(true) }.into();
        let say = |muted: bool, from: GUID| {
            let mut about = AUDIO_VOLUME_NOTIFICATION_DATA { guidEventContext: from, bMuted: muted.into(), ..Default::default() };
            unsafe { told.OnNotify(&mut about) }.unwrap();
            heard.try_iter().map(|m| if let Msg::Mute { on, ours, .. } = m { (on, ours) } else { panic!() }).collect::<Vec<_>>()
        };
        assert_eq!(say(true, GUID::zeroed()), vec![], "only the level changed");
        assert_eq!(say(false, GUID::zeroed()), vec![(false, false)]);
        assert_eq!(say(false, GUID::zeroed()), vec![]);
        assert_eq!(say(true, OURS), vec![(true, true)]);
    }

    #[test]
    fn plugging_something_in_wakes_it() {
        let (tell, heard) = channel();
        let told: IMMNotificationClient = Plugs(tell).into();
        unsafe {
            told.OnDeviceAdded(windows::core::w!("x")).unwrap();
            told.OnDeviceStateChanged(windows::core::w!("x"), DEVICE_STATE_ACTIVE).unwrap();
            told.OnDeviceRemoved(windows::core::w!("x")).unwrap();
            told.OnPropertyValueChanged(windows::core::w!("x"), PKEY_Device_DeviceDesc).unwrap();
        }
        assert_eq!(heard.try_iter().filter(|m| matches!(m, Msg::Look)).count(), 3);
    }

    #[test]
    fn it_says_what_a_microphone_is_plugged_in_with() {
        assert_eq!(["HDAUDIO", "USB", "BTHHFENUM", "ROOT", "XBOX"].map(link), [Link::BuiltIn, Link::Usb, Link::Bluetooth, Link::Program, Link::Other]);
    }

    /// The promise that it can't hear him. Opening a microphone takes one of these, and none is in this crate.
    #[test]
    fn nothing_in_here_can_open_a_microphone() {
        let words = ["IAudio", "Client"].concat();
        let others = [["wave", "In"].concat(), ["IMF", "Source"].concat(), ["Audio", "Graph"].concat()];
        for (name, text) in [("device", include_str!("device.rs")), ("keep", include_str!("keep.rs")), ("lib", include_str!("lib.rs")), ("who", include_str!("who.rs")), ("record", include_str!("record.rs"))] {
            for word in others.iter().chain([&words]) {
                let found = text.lines().filter(|l| l.contains(word) && !l.trim_start().starts_with("//")).count();
                assert_eq!(found, 0, "{name}.rs has {word}");
            }
        }
    }
}
