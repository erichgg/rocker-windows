//! What Windows calls when something about sound changes. Each only passes the news to the one thread that looks.

use std::sync::mpsc::Sender;

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolumeCallback, IAudioEndpointVolumeCallback_Impl};
use windows::Win32::Media::Audio::*;
use windows::core::{BOOL, GUID, PCWSTR, Ref, Result, implement};

use super::Msg;

fn tell(to: &Sender<Msg>, what: Msg) -> Result<()> {
    let _ = to.send(what);
    Ok(())
}

/// An output was plugged in, removed, or picked for everything.
#[implement(IMMNotificationClient)]
pub(crate) struct Outputs(pub(crate) Sender<Msg>);

impl IMMNotificationClient_Impl for Outputs_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        tell(&self.0, Msg::List)
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        tell(&self.0, Msg::List)
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        tell(&self.0, Msg::List)
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if flow == eRender && role == eMultimedia { tell(&self.0, Msg::List) } else { Ok(()) }
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

/// The volume of a whole output.
#[implement(IAudioEndpointVolumeCallback)]
pub(crate) struct Level(pub(crate) Sender<Msg>, pub(crate) GUID);

impl IAudioEndpointVolumeCallback_Impl for Level_Impl {
    fn OnNotify(&self, about: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        if unsafe { about.as_ref() }.is_some_and(|a| a.guidEventContext == self.1) { Ok(()) } else { tell(&self.0, Msg::Levels) }
    }
}

/// An app started its first sound on an output.
#[implement(IAudioSessionNotification)]
pub(crate) struct Sessions(pub(crate) Sender<Msg>);

impl IAudioSessionNotification_Impl for Sessions_Impl {
    fn OnSessionCreated(&self, _: Ref<IAudioSessionControl>) -> Result<()> {
        tell(&self.0, Msg::List)
    }
}

/// One stream of an app's sound.
#[implement(IAudioSessionEvents)]
pub(crate) struct Stream(pub(crate) Sender<Msg>, pub(crate) GUID);

impl IAudioSessionEvents_Impl for Stream_Impl {
    fn OnDisplayNameChanged(&self, _: &PCWSTR, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnIconPathChanged(&self, _: &PCWSTR, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnSimpleVolumeChanged(&self, _: f32, _: BOOL, from: *const GUID) -> Result<()> {
        if unsafe { from.as_ref() } == Some(&self.1) { Ok(()) } else { tell(&self.0, Msg::Levels) }
    }
    fn OnChannelVolumeChanged(&self, _: u32, _: *const f32, _: u32, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnGroupingParamChanged(&self, _: *const GUID, _: *const GUID) -> Result<()> {
        Ok(())
    }
    fn OnStateChanged(&self, _: AudioSessionState) -> Result<()> {
        tell(&self.0, Msg::Levels)
    }
    fn OnSessionDisconnected(&self, _: AudioSessionDisconnectReason) -> Result<()> {
        tell(&self.0, Msg::List)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use windows::core::w;

    use super::*;

    /// No one here can pull a plug, so this calls what Windows would call, through the same table of calls.
    #[test]
    fn plugging_in_and_removing_an_output_wakes_the_panel() {
        let (tell, heard) = channel();
        let told: IMMNotificationClient = Outputs(tell).into();
        let lists = || heard.try_iter().filter(|m| matches!(m, Msg::List)).count();
        unsafe {
            told.OnDeviceAdded(w!("headphones")).unwrap();
            assert_eq!(lists(), 1);
            told.OnDeviceStateChanged(w!("headphones"), DEVICE_STATE_UNPLUGGED).unwrap();
            assert_eq!(lists(), 1);
            told.OnDeviceRemoved(w!("headphones")).unwrap();
            assert_eq!(lists(), 1);
            told.OnDefaultDeviceChanged(eRender, eMultimedia, w!("speakers")).unwrap();
            assert_eq!(lists(), 1);
            // A microphone is none of the panel's business.
            told.OnDefaultDeviceChanged(eCapture, eMultimedia, w!("microphone")).unwrap();
            assert_eq!(lists(), 0);
        }
    }
}
