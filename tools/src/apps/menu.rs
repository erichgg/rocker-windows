//! Everything in the Start menu's list of apps, from Windows' own shell. It ties the name Windows notes an app under to
//! the program it opens, and it's the only list with the Store's apps in it.

use std::ffi::c_void;

use windows::Win32::Foundation::{ERROR_SUCCESS, SIZE};
use windows::Win32::Graphics::Gdi::DeleteObject;
use windows::Win32::Storage::EnhancedStorage::PKEY_Link_TargetParsingPath;
use windows::Win32::Storage::Packaging::Appx::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::*;
use windows::core::{HSTRING, Interface, PWSTR, Result, w};

use crate::program::{self, Picture};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Item {
    pub name: String,
    /// What Windows calls it, such as `Some.App` or `Family_abc!App`.
    pub id: String,
    /// The program it opens, in lower case. None for one from the Store.
    pub program: Option<String>,
}

impl Item {
    /// The Store's name for the app, without which of its parts this is.
    pub fn family(&self) -> Option<&str> {
        self.id.split_once('!').map(|(family, _)| family).filter(|f| f.contains('_'))
    }
}

/// Needs COM on this thread.
pub fn read() -> Result<Vec<Item>> {
    unsafe {
        let all: IShellItem = SHCreateItemFromParsingName(w!("shell:AppsFolder"), None)?;
        let each: IEnumShellItems = all.BindToHandler(None, &BHID_EnumItems)?;
        let mut found = vec![];
        loop {
            let mut some = [const { None }; 32];
            let mut count = 0;
            let _ = each.Next(&mut some, Some(&mut count));
            for item in some.iter().flatten() {
                let text = |what| item.GetDisplayName(what).map(|t| taken(t)).unwrap_or_default();
                let program = item.cast::<IShellItem2>().and_then(|i| i.GetString(&PKEY_Link_TargetParsingPath)).map(|t| taken(t)).ok().filter(|p| p.contains('\\'));
                found.push(Item { name: text(SIGDN_NORMALDISPLAY), id: text(SIGDN_PARENTRELATIVEPARSING), program: program.map(|p| p.to_lowercase()) });
            }
            if count == 0 {
                return Ok(found);
            }
        }
    }
}

unsafe fn taken(text: PWSTR) -> String {
    unsafe {
        let own = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0 as *const c_void));
        own
    }
}

/// An app's picture the way the Start menu draws it. Needs COM on this thread.
pub fn picture(id: &str, size: usize) -> Option<Picture> {
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(format!("shell:AppsFolder\\{id}")), None).ok()?;
        let bitmap = item.GetImage(SIZE { cx: size as i32, cy: size as i32 }, SIIGBF_ICONONLY).ok()?;
        let picture = program::from_bitmap(bitmap, size);
        let _ = DeleteObject(bitmap.into());
        picture
    }
}

/// Where a Store app's files are, or None when it's a part of Windows.
pub fn package_folder(family: &str) -> Option<String> {
    unsafe {
        let family = HSTRING::from(family);
        let (mut count, mut length) = (0, 0);
        let _ = GetPackagesByPackageFamily(&family, &mut count, None, &mut length, None);
        if count == 0 || length == 0 {
            return None;
        }
        let (mut names, mut text) = (vec![PWSTR::null(); count as usize], vec![0u16; length as usize]);
        if GetPackagesByPackageFamily(&family, &mut count, Some(names.as_mut_ptr()), &mut length, Some(PWSTR(text.as_mut_ptr()))) != ERROR_SUCCESS {
            return None;
        }
        let name = *names.first()?;
        let mut origin = PackageOrigin::default();
        if GetStagedPackageOrigin(name, &mut origin) == ERROR_SUCCESS && origin == PackageOrigin_Inbox {
            return None;
        }
        let mut length = 1024;
        let mut path = [0u16; 1024];
        if GetPackagePathByFullName(name, &mut length, Some(PWSTR(path.as_mut_ptr()))) != ERROR_SUCCESS {
            return None;
        }
        Some(String::from_utf16_lossy(&path[..length.saturating_sub(1) as usize]).to_lowercase())
    }
}

/// `Name_1.2.3_x64__hash`, which is in the name of its folder, as `name_hash`.
pub fn family_in(path: &str) -> Option<String> {
    let low = path.to_lowercase();
    let folder = low.split("\\windowsapps\\").nth(1)?.split('\\').next()?;
    let parts: Vec<&str> = folder.split('_').collect();
    (parts.len() == 5).then(|| format!("{}_{}", parts[0], parts[4]))
}
