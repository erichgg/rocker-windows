//! Minimal Windows HID access. Everything above this talks through the two port traits, so tests can
//! stand in for a device.

use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
use windows_sys::Win32::Devices::HumanInterfaceDevice::*;
use windows_sys::Win32::Devices::Properties::{DEVPKEY_Device_ContainerId, DEVPROP_TYPE_GUID};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::IO::*;
use windows_sys::Win32::System::Threading::*;

use crate::error::{Error, Result};
use crate::fake;

/// Feature reports: one request, then the reply is polled.
pub trait FeaturePort {
    fn set(&self, data: &[u8]) -> Result<()>;
    fn get(&self) -> Result<Vec<u8>>;
}

/// Output and input reports.
pub trait ReportPort {
    fn write(&self, data: &[u8]) -> Result<()>;
    /// None when nothing arrived in time.
    fn read(&self, timeout_ms: u32) -> Result<Option<Vec<u8>>>;
}

#[derive(Debug, Clone)]
pub struct HidInfo {
    path: Vec<u16>,
    pub vid: u16,
    pub pid: u16,
    pub page: u16,
    pub usage: u16,
    pub input_len: usize,
    pub output_len: usize,
    pub feature_len: usize,
}

impl HidInfo {
    pub(crate) fn fake(name: &str, vid: u16, pid: u16, page: u16, usage: u16, feature_len: usize) -> HidInfo {
        HidInfo { path: name.encode_utf16().collect(), vid, pid, page, usage, input_len: 65, output_len: 65, feature_len }
    }
}

/// Open a device for feature reports.
pub fn open_feature(info: &HidInfo) -> Result<Box<dyn FeaturePort>> {
    if fake::on() { Ok(Box::new(fake::port(fake::name_of(info.pid)))) } else { Ok(Box::new(Feature::open(info)?)) }
}

/// Open a device for input and output reports.
pub fn open_stream(info: &HidInfo) -> Result<Box<dyn ReportPort>> {
    if fake::on() { Ok(Box::new(fake::port(fake::name_of(info.pid)))) } else { Ok(Box::new(Stream::open(info)?)) }
}

fn last_error(what: &'static str) -> Error {
    Error::Windows { what, code: unsafe { GetLastError() } }
}

struct Handle(HANDLE);

impl Handle {
    fn open(path: &[u16], access: u32, flags: u32) -> Result<Handle> {
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
        let h = unsafe { CreateFileW(path.as_ptr(), access, share, null(), OPEN_EXISTING, flags, null_mut()) };
        if h == INVALID_HANDLE_VALUE { Err(last_error("opening the device")) } else { Ok(Handle(h)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// Every HID collection on the PC.
pub fn enumerate() -> Vec<HidInfo> {
    if let Some(stand_ins) = fake::enumerate() { return stand_ins; }
    present(|h, _, _| h)
}

// Only the inventory asks for labels and groups. Normal lighting and mouse reads
// still just need the report descriptors.
fn present<T>(mut keep: impl FnMut(HidInfo, HDEVINFO, &SP_DEVINFO_DATA) -> T) -> Vec<T> {
    let mut out = Vec::new();
    unsafe {
        let mut guid = std::mem::zeroed();
        HidD_GetHidGuid(&mut guid);
        let set = SetupDiGetClassDevsW(&guid, null(), null_mut(), DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
        if set == -1 {
            return out;
        }
        for i in 0.. {
            let mut data = SP_DEVICE_INTERFACE_DATA {
                cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                ..std::mem::zeroed()
            };
            if SetupDiEnumDeviceInterfaces(set, null(), &guid, i, &mut data) == 0 {
                break;
            }
            let mut need = 0u32;
            SetupDiGetDeviceInterfaceDetailW(set, &data, null_mut(), 0, &mut need, null_mut());
            // u64s keep the buffer aligned for the struct at its start.
            let mut buf = vec![0u64; (need as usize).div_ceil(8).max(1)];
            let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            let mut node = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..std::mem::zeroed() };
            if need < 6 || SetupDiGetDeviceInterfaceDetailW(set, &data, detail, need, null_mut(), &mut node) == 0 {
                continue;
            }
            let units = std::slice::from_raw_parts((buf.as_ptr() as *const u8).add(4) as *const u16, (need as usize - 4) / 2);
            let mut path: Vec<u16> = units.iter().copied().take_while(|&c| c != 0).collect();
            path.push(0);
            if let Some(h) = describe(path) { out.push(keep(h, set, &node)); }
        }
        SetupDiDestroyDeviceInfoList(set);
    }
    out
}

fn describe(path: Vec<u16>) -> Option<HidInfo> {
    // Zero access is enough to ask what a collection is, and works on keyboards and mice too.
    let h = Handle::open(&path, 0, 0).ok()?;
    unsafe {
        let mut attrs = HIDD_ATTRIBUTES { Size: size_of::<HIDD_ATTRIBUTES>() as u32, ..std::mem::zeroed() };
        let mut parsed: PHIDP_PREPARSED_DATA = 0;
        if !HidD_GetAttributes(h.0, &mut attrs) || !HidD_GetPreparsedData(h.0, &mut parsed) {
            return None;
        }
        let mut caps: HIDP_CAPS = std::mem::zeroed();
        let status = HidP_GetCaps(parsed, &mut caps);
        HidD_FreePreparsedData(parsed);
        if status != HIDP_STATUS_SUCCESS { return None }
        Some(HidInfo {
            path,
            vid: attrs.VendorID,
            pid: attrs.ProductID,
            page: caps.UsagePage,
            usage: caps.Usage,
            input_len: caps.InputReportByteLength as usize,
            output_len: caps.OutputReportByteLength as usize,
            feature_len: caps.FeatureReportByteLength as usize,
        })
    }
}

/// Feature reports over a zero-access handle, so keyboard and mouse collections open too.
mod inventory;
pub use inventory::{connected, Peripheral};

struct Feature {
    handle: Handle,
    len: usize,
}

impl Feature {
    fn open(info: &HidInfo) -> Result<Feature> {
        Ok(Feature { handle: Handle::open(&info.path, 0, 0)?, len: info.feature_len })
    }
}

impl FeaturePort for Feature {
    fn set(&self, data: &[u8]) -> Result<()> {
        let mut buf = data.to_vec();
        buf.resize(self.len, 0);
        let ok = unsafe { HidD_SetFeature(self.handle.0, buf.as_ptr() as *const c_void, self.len as u32) };
        if ok { Ok(()) } else { Err(last_error("sending to the device")) }
    }

    fn get(&self) -> Result<Vec<u8>> {
        let mut buf = vec![0u8; self.len];
        let ok = unsafe { HidD_GetFeature(self.handle.0, buf.as_mut_ptr() as *mut c_void, self.len as u32) };
        if ok { Ok(buf) } else { Err(last_error("reading from the device")) }
    }
}

/// Output and input reports with timeouts.
struct Stream {
    handle: Handle,
    input_len: usize,
    output_len: usize,
}

impl Stream {
    fn open(info: &HidInfo) -> Result<Stream> {
        let handle = Handle::open(&info.path, GENERIC_READ | GENERIC_WRITE, FILE_FLAG_OVERLAPPED)?;
        Ok(Stream { handle, input_len: info.input_len, output_len: info.output_len })
    }

    /// Start one overlapped read or write and wait for it. None means it timed out and was cancelled.
    /// The buffer and OVERLAPPED stay alive because this never returns while Windows still owns them.
    fn io(&self, timeout_ms: u32, start: impl FnOnce(*mut OVERLAPPED) -> i32) -> Result<Option<u32>> {
        const WHAT: &str = "talking to the device";
        unsafe {
            let event = CreateEventW(null(), 1, 0, null());
            if event.is_null() {
                return Err(last_error(WHAT));
            }
            let event = Handle(event);
            let mut ov = OVERLAPPED { hEvent: event.0, ..Default::default() };
            let mut done = 0u32;
            if start(&mut ov) == 0 && GetLastError() != ERROR_IO_PENDING {
                return Err(last_error(WHAT));
            }
            if WaitForSingleObject(event.0, timeout_ms) != WAIT_OBJECT_0 {
                CancelIo(self.handle.0);
                // It may have finished just before the cancel; if so the result counts.
                let finished = GetOverlappedResult(self.handle.0, &ov, &mut done, 1) != 0;
                return Ok(finished.then_some(done));
            }
            if GetOverlappedResult(self.handle.0, &ov, &mut done, 0) == 0 {
                return Err(last_error(WHAT));
            }
            Ok(Some(done))
        }
    }
}

impl ReportPort for Stream {
    fn write(&self, data: &[u8]) -> Result<()> {
        let mut buf = data.to_vec();
        buf.resize(self.output_len, 0);
        let n = self.output_len as u32;
        match self.io(1000, |ov| unsafe { WriteFile(self.handle.0, buf.as_ptr(), n, null_mut(), ov) })? {
            Some(_) => Ok(()),
            None => Err(Error::Timeout("the device didn't take the message within a second".into())),
        }
    }

    fn read(&self, timeout_ms: u32) -> Result<Option<Vec<u8>>> {
        let mut buf = vec![0u8; self.input_len];
        let n = self.input_len as u32;
        let ptr = buf.as_mut_ptr();
        let done = self.io(timeout_ms, |ov| unsafe { ReadFile(self.handle.0, ptr, n, null_mut(), ov) })?;
        Ok(done.map(|n| {
            buf.truncate(n as usize);
            buf
        }))
    }
}
