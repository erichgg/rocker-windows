//! The registry, read as plain values. Everything here can be pointed at a made-up branch, so a test never reads or
//! changes the real one.

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, PWSTR, Result};

/// The part for him, or the part for everyone.
#[derive(Debug, Clone)]
pub struct Hive {
    pub root: HKEY,
    /// Empty for the real one.
    pub under: String,
}

// It's only a number that names one of Windows' own roots.
unsafe impl Send for Hive {}
unsafe impl Sync for Hive {}

#[derive(Debug, Clone)]
pub struct Pc {
    pub him: Hive,
    pub everyone: Hive,
}

impl Pc {
    pub fn real() -> Pc {
        Pc { him: Hive { root: HKEY_CURRENT_USER, under: String::new() }, everyone: Hive { root: HKEY_LOCAL_MACHINE, under: String::new() } }
    }

    /// A made-up PC, all of it under one key that belongs to a test.
    pub fn made_up(key: &str) -> Pc {
        let part = |name: &str| Hive { root: HKEY_CURRENT_USER, under: format!("{key}\\{name}\\") };
        Pc { him: part("him"), everyone: part("everyone") }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Value {
    pub name: String,
    pub kind: REG_VALUE_TYPE,
    pub bytes: Vec<u8>,
}

impl Value {
    pub fn text(&self) -> String {
        let text: Vec<u16> = self.bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
        String::from_utf16_lossy(&text)
    }

    pub fn number(&self) -> Option<u32> {
        (self.kind == REG_DWORD).then_some(u32::from_le_bytes(self.bytes.get(..4)?.try_into().ok()?))
    }
}

pub struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

impl Hive {
    fn open_for(&self, path: &str, rights: REG_SAM_FLAGS) -> Result<Key> {
        let mut key = HKEY::default();
        unsafe { RegOpenKeyExW(self.root, &HSTRING::from(format!("{}{path}", self.under)), None, rights | KEY_WOW64_64KEY, &mut key) }.ok()?;
        Ok(Key(key))
    }

    pub fn open(&self, path: &str) -> Option<Key> {
        self.open_for(path, KEY_READ).ok()
    }

    pub fn write(&self, path: &str, name: &str, kind: REG_VALUE_TYPE, bytes: &[u8]) -> Result<()> {
        let mut key = HKEY::default();
        unsafe {
            RegCreateKeyExW(self.root, &HSTRING::from(format!("{}{path}", self.under)), None, None, REG_OPTION_NON_VOLATILE, KEY_WRITE | KEY_WOW64_64KEY, None, &mut key, None).ok()?;
            let key = Key(key);
            RegSetValueExW(key.0, &HSTRING::from(name), None, kind, Some(bytes)).ok()
        }
    }

    pub fn write_text(&self, path: &str, name: &str, text: &str) -> Result<()> {
        let bytes: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        self.write(path, name, REG_SZ, &bytes)
    }
}

impl Key {
    pub fn raw(&self) -> HKEY {
        self.0
    }

    pub fn keys(&self) -> Vec<String> {
        let mut found = vec![];
        for i in 0.. {
            let (mut name, mut length) = ([0u16; 260], 260);
            if unsafe { RegEnumKeyExW(self.0, i, Some(PWSTR(name.as_mut_ptr())), &mut length, None, None, None, None) } != ERROR_SUCCESS {
                break;
            }
            found.push(String::from_utf16_lossy(&name[..length as usize]));
        }
        found
    }

    pub fn values(&self) -> Vec<Value> {
        let (mut longest_name, mut longest) = (0, 0);
        if unsafe { RegQueryInfoKeyW(self.0, None, None, None, None, None, None, None, Some(&mut longest_name), Some(&mut longest), None, None) } != ERROR_SUCCESS {
            return vec![];
        }
        let (mut name, mut data) = (vec![0u16; longest_name as usize + 1], vec![0u8; longest as usize + 2]);
        let mut found = vec![];
        for i in 0.. {
            let (mut length, mut size, mut kind) = (name.len() as u32, data.len() as u32, 0);
            if unsafe { RegEnumValueW(self.0, i, Some(PWSTR(name.as_mut_ptr())), &mut length, None, Some(&mut kind), Some(data.as_mut_ptr()), Some(&mut size)) } != ERROR_SUCCESS {
                break;
            }
            found.push(Value { name: String::from_utf16_lossy(&name[..length as usize]), kind: REG_VALUE_TYPE(kind), bytes: data[..size as usize].to_vec() });
        }
        found
    }

    pub fn inside(&self, name: &str) -> Option<Key> {
        let mut key = HKEY::default();
        unsafe { RegOpenKeyExW(self.0, &HSTRING::from(name), None, KEY_READ | KEY_WOW64_64KEY, &mut key) }.ok().ok()?;
        Some(Key(key))
    }
}

/// One of them by name, whatever its capitals.
pub fn one<'a>(values: &'a [Value], name: &str) -> Option<&'a Value> {
    values.iter().find(|v| v.name.eq_ignore_ascii_case(name))
}
