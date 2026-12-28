//! UNDOCUMENTED. Sending one app, or everything, to other speakers. Windows' own Settings page does it with these two
//! calls, and Microsoft doesn't describe either. An update can take them away, so everything that depends on them is in
//! this one file. If a check here fails, the choice isn't offered, and the sliders don't notice.
//!
//! The shapes were read from EarTrumpet's source (File-New-Project/EarTrumpet) on 26 December 2026 and
//! checked on Windows build 26300.

use std::ffi::c_void;
use std::mem::transmute;

use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Media::Audio::{EDataFlow, ERole, eConsole, eMultimedia, eRender};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::WinRT::RoGetActivationFactory;
use windows::core::{Error, GUID, HRESULT, HSTRING, IInspectable, IUnknown, Interface, PCWSTR, Result, h};

/// One app's place. The same since the first Windows 11. Each older shape has a different number, so a shape we don't
/// know is refused by Windows itself and never called by mistake.
const ONE_APP: GUID = GUID::from_u128(0xab3d4648_e242_459f_b02f_541c70306324);
/// Every object from the Windows Runtime starts with 6 calls, and this one has 19 more before the two used here.
const SET_ONE: usize = 6 + 19;
const GET_ONE: usize = SET_ONE + 1;

const EVERYTHING_CLASS: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const EVERYTHING: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
/// Every object starts with 3 calls. The first one after them reads an output's own sound format.
const GET_FORMAT: usize = 3;
const SET_DEFAULT: usize = 3 + 10;

/// How this call writes an output's name: the usual one, with this before and after it.
const BEFORE: &str = "\\\\?\\SWD#MMDEVAPI#";
const AFTER: &str = "#{e6327cad-dcec-4949-ae8a-991e976a79d2}";

type SetOne = unsafe extern "system" fn(*mut c_void, u32, EDataFlow, ERole, *mut c_void) -> HRESULT;
type GetOne = unsafe extern "system" fn(*mut c_void, u32, EDataFlow, ERole, *mut *mut c_void) -> HRESULT;
type GetFormat = unsafe extern "system" fn(*mut c_void, PCWSTR, *mut *mut c_void) -> HRESULT;
type SetDefault = unsafe extern "system" fn(*mut c_void, PCWSTR, ERole) -> HRESULT;

/// An object with one of the shapes above, and nothing else.
struct Shape(IUnknown);

impl Shape {
    fn of(object: &IUnknown, id: &GUID) -> Result<Shape> {
        unsafe {
            let mut raw = std::ptr::null_mut();
            object.query(id, &mut raw).ok()?;
            Ok(Shape(IUnknown::from_raw(raw)))
        }
    }

    /// The call at this place in its list.
    unsafe fn call(&self, at: usize) -> (*mut c_void, *const c_void) {
        let this = self.0.as_raw();
        (this, unsafe { *(*(this as *const *const *const c_void)).add(at) })
    }
}

/// Where one app plays.
pub struct OneApp(Shape);

impl OneApp {
    /// Some only when Windows still has the call, and it answers a harmless question about this program.
    pub fn find() -> Result<OneApp> {
        let factory: IInspectable = unsafe { RoGetActivationFactory(h!("Windows.Media.Internal.AudioPolicyConfig")) }?;
        let one = OneApp(Shape::of(&factory.cast()?, &ONE_APP)?);
        one.read(std::process::id())?;
        Ok(one)
    }

    /// The output chosen for the app this process belongs to. None when it follows everything else.
    pub fn read(&self, process: u32) -> Result<Option<String>> {
        unsafe {
            let (this, call) = self.0.call(GET_ONE);
            let mut text = std::ptr::null_mut();
            transmute::<*const c_void, GetOne>(call)(this, process, eRender, eMultimedia, &mut text).ok()?;
            let text: HSTRING = transmute(text);
            let text = text.to_string();
            if text.is_empty() {
                return Ok(None);
            }
            // Anything else in there means the answer has changed shape, and then it can't be trusted.
            let id = text.strip_prefix(BEFORE).and_then(|t| t.strip_suffix(AFTER));
            id.map(|id| Some(id.to_string())).ok_or_else(|| Error::new(E_FAIL, "an output's name has a new shape"))
        }
    }

    /// Send the app to this output, or None to follow everything else. Windows remembers it for the app's program file,
    /// so it's still set after a restart. It's read back, because a call that says yes and does nothing is worse than none.
    pub fn choose(&self, process: u32, output: Option<&str>) -> Result<()> {
        let name = output.map(|id| HSTRING::from(format!("{BEFORE}{id}{AFTER}"))).unwrap_or_default();
        unsafe {
            let (this, call) = self.0.call(SET_ONE);
            for role in [eMultimedia, eConsole] {
                transmute::<*const c_void, SetOne>(call)(this, process, eRender, role, *transmute::<&HSTRING, &*mut c_void>(&name)).ok()?;
            }
        }
        match self.read(process)?.as_deref() == output {
            true => Ok(()),
            false => Err(Error::new(E_FAIL, "Windows took the change but didn't keep it")),
        }
    }
}

/// Where everything plays, except the apps with a place of their own.
pub struct Everything(Shape);

impl Everything {
    /// Some only when Windows still has the call, and reading this output's format through it works.
    pub fn find(output: &str) -> Result<Everything> {
        unsafe {
            let object: IUnknown = CoCreateInstance(&EVERYTHING_CLASS, None, CLSCTX_INPROC_SERVER)?;
            let shape = Shape::of(&object, &EVERYTHING)?;
            let (this, call) = shape.call(GET_FORMAT);
            let mut format = std::ptr::null_mut();
            transmute::<*const c_void, GetFormat>(call)(this, PCWSTR(HSTRING::from(output).as_ptr()), &mut format).ok()?;
            // Sound comes at 8,000 to 768,000 samples a second. Anything else isn't a format.
            let rate = if format.is_null() { 0 } else { (*(format as *const windows::Win32::Media::Audio::WAVEFORMATEX)).nSamplesPerSec };
            CoTaskMemFree(Some(format));
            match (8_000..=768_000).contains(&rate) {
                true => Ok(Everything(shape)),
                false => Err(Error::new(E_FAIL, "the answer isn't a sound format")),
            }
        }
    }

    pub fn choose(&self, output: &str) -> Result<()> {
        let name = HSTRING::from(output);
        unsafe {
            let (this, call) = self.0.call(SET_DEFAULT);
            for role in [eConsole, eMultimedia] {
                transmute::<*const c_void, SetDefault>(call)(this, PCWSTR(name.as_ptr()), role).ok()?;
            }
        }
        Ok(())
    }
}
