//! The NVIDIA card, through its driver's own library, and how much of its memory each process has, through Windows'
//! counters. A PC without one simply has no graphics figures.

use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::mem::{size_of, transmute, zeroed};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows_sys::Win32::System::Performance::*;

use super::read::wide;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    pub name: String,
    pub memory: u64,
    pub used: u64,
    /// Percent.
    pub busy: u32,
    pub celsius: u32,
    /// Bytes of the card's memory, by process number.
    pub by_process: HashMap<u32, u64>,
}

type Device = *mut c_void;
type Ask<T> = unsafe extern "C" fn(Device, *mut T) -> i32;

#[repr(C)]
#[derive(Default)]
struct Load {
    card: u32,
    memory: u32,
}

#[repr(C)]
#[derive(Default)]
struct Room {
    total: u64,
    free: u64,
    used: u64,
}

pub struct Card {
    library: HMODULE,
    device: Device,
    name: String,
    load: Ask<Load>,
    room: Ask<Room>,
    heat: unsafe extern "C" fn(Device, i32, *mut u32) -> i32,
    counters: Option<Counters>,
}

impl Card {
    pub fn open() -> Option<Card> {
        unsafe {
            let library = LoadLibraryExW(wide("nvml.dll").as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if library.is_null() {
                return None;
            }
            let card = Card::with(library);
            if card.is_none() {
                FreeLibrary(library);
            }
            card
        }
    }

    unsafe fn with(library: HMODULE) -> Option<Card> {
        unsafe {
            let find = |name: &CStr| GetProcAddress(library, name.as_ptr().cast());
            let begin: unsafe extern "C" fn() -> i32 = transmute(find(c"nvmlInit_v2")?);
            let first: unsafe extern "C" fn(u32, *mut Device) -> i32 = transmute(find(c"nvmlDeviceGetHandleByIndex_v2")?);
            let called: unsafe extern "C" fn(Device, *mut c_char, u32) -> i32 = transmute(find(c"nvmlDeviceGetName")?);
            let load: Ask<Load> = transmute(find(c"nvmlDeviceGetUtilizationRates")?);
            let room: Ask<Room> = transmute(find(c"nvmlDeviceGetMemoryInfo")?);
            let heat = transmute::<unsafe extern "system" fn() -> isize, unsafe extern "C" fn(Device, i32, *mut u32) -> i32>(find(c"nvmlDeviceGetTemperature")?);
            let (mut device, mut name) = (null_mut(), [0 as c_char; 96]);
            if begin() != 0 || first(0, &mut device) != 0 {
                return None;
            }
            called(device, name.as_mut_ptr(), name.len() as u32 - 1);
            let name = CStr::from_ptr(name.as_ptr()).to_string_lossy().into_owned();
            Some(Card { library, device, name, load, room, heat, counters: Counters::open() })
        }
    }

    pub fn read(&mut self) -> Option<State> {
        let (mut load, mut room, mut celsius) = (Load::default(), Room::default(), 0);
        unsafe {
            if (self.room)(self.device, &mut room) != 0 {
                return None;
            }
            (self.load)(self.device, &mut load);
            (self.heat)(self.device, 0, &mut celsius);
        }
        let by_process = self.counters.as_mut().map(Counters::read).unwrap_or_default();
        Some(State { name: self.name.clone(), memory: room.total, used: room.used, busy: load.card, celsius, by_process })
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        unsafe {
            if let Some(end) = GetProcAddress(self.library, c"nvmlShutdown".as_ptr().cast()) {
                end();
            }
            FreeLibrary(self.library);
        }
    }
}

struct Counters {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}

impl Counters {
    fn open() -> Option<Counters> {
        unsafe {
            let (mut query, mut counter) = (zeroed(), zeroed());
            if PdhOpenQueryW(null(), 0, &mut query) != 0 {
                return None;
            }
            let good = PdhAddEnglishCounterW(query, wide("\\GPU Process Memory(*)\\Dedicated Usage").as_ptr(), 0, &mut counter) == 0;
            let counters = Counters { query, counter };
            good.then_some(counters)
        }
    }

    fn read(&mut self) -> HashMap<u32, u64> {
        let mut found = HashMap::new();
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return found;
            }
            let (mut size, mut count) = (0, 0);
            if PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_LARGE, &mut size, &mut count, null_mut()) != PDH_MORE_DATA {
                return found;
            }
            // The names come after the numbers in the same piece of memory.
            let mut buffer = vec![0u64; size as usize / 8 + 1];
            let items = buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            debug_assert!(size as usize >= count as usize * size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>());
            if PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_LARGE, &mut size, &mut count, items) != 0 {
                return found;
            }
            for item in std::slice::from_raw_parts(items, count as usize) {
                // pid_1234_luid_0x00000000_0x0000C6F4_phys_0
                let digits = (0..).map(|i| *item.szName.add(4 + i)).map_while(|c| char::from_u32(c as u32)?.to_digit(10));
                let id = digits.fold(0u32, |n, d| n.wrapping_mul(10).wrapping_add(d));
                *found.entry(id).or_default() += item.FmtValue.Anonymous.largeValue.max(0) as u64;
            }
        }
        found
    }
}

impl Drop for Counters {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.query) };
    }
}
