//! Explorer owns the list and its commands. Only invoke a verified chevron.
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::*,
        System::{Com::*, Variant::VARIANT},
        UI::{Accessibility::*, WindowsAndMessaging::*},
    },
    core::{BOOL, w},
};

pub fn owner(h: HWND) -> u32 {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(h, Some(&mut pid));
    }
    pid
}

pub fn list(pid: u32) -> Option<HWND> {
    for class in [
        w!("TopLevelWindowForOverflowXamlIsland"),
        w!("NotifyIconOverflowWindow"),
    ] {
        let mut after = None;
        unsafe {
            while let Ok(h) = FindWindowExW(None, after, class, None) {
                if owner(h) == pid && IsWindowVisible(h).as_bool() {
                    return Some(h);
                }
                after = Some(h);
            }
        }
    }
    None
}

pub fn close(h: HWND, pid: u32) {
    if list(pid) != Some(h) {
        return;
    }
    unsafe {
        let _ = PostMessageW(Some(h), WM_CANCELMODE, WPARAM(0), LPARAM(0));
        if list(pid) == Some(h) {
            let _ = ShowWindowAsync(h, SW_HIDE);
        }
    }
}

unsafe extern "system" fn bridge(h: HWND, data: LPARAM) -> BOOL {
    let mut name = [0u16; 96];
    unsafe {
        let n = GetClassNameW(h, &mut name);
        if String::from_utf16_lossy(&name[..n as usize])
            == "Windows.UI.Composition.DesktopWindowContentBridge"
        {
            (*(data.0 as *mut Vec<HWND>)).push(h);
        }
    }
    BOOL(1)
}

fn find(uia: &IUIAutomation2, root: HWND) -> windows::core::Result<Option<IUIAutomationElement>> {
    unsafe {
        let root = uia.ElementFromHandle(root)?;
        let id = uia.CreatePropertyCondition(
            UIA_AutomationIdPropertyId,
            &VARIANT::from("SystemTrayIcon"),
        )?;
        let class = uia.CreatePropertyCondition(
            UIA_ClassNamePropertyId,
            &VARIANT::from("SystemTray.NormalButton"),
        )?;
        let buttons = root.FindAll(TreeScope_Descendants, &uia.CreateAndCondition(&id, &class)?)?;
        let n = buttons.Length()?;
        if n == 0 {
            return Ok(None);
        }
        // SystemTrayIcon alone also matches volume and the clock.
        let text = uia.CreatePropertyCondition(
            UIA_AutomationIdPropertyId,
            &VARIANT::from("InnerTextBlock"),
        )?;
        let cache = uia.CreateCacheRequest()?;
        cache.SetTreeFilter(&uia.RawViewCondition()?)?;
        cache.AddProperty(UIA_NamePropertyId)?;
        let mut single = None;
        for i in 0..n.min(32) {
            let button = buttons.GetElement(i)?;
            if !button.CurrentIsEnabled()?.as_bool() {
                continue;
            }
            let glyphs = button.FindAllBuildCache(TreeScope_Descendants, &text, &cache)?;
            for j in 0..glyphs.Length()? {
                let glyph = glyphs.GetElement(j)?.CachedName()?.to_string();
                if glyph
                    .chars()
                    .any(|c| matches!(c, '\u{e971}' | '\u{e972}' | '\u{e70e}' | '\u{e70d}'))
                {
                    return Ok(Some(button));
                }
            }
            if n == 1 && glyphs.Length()? == 0 {
                single = Some(button);
            }
        }
        Ok(single)
    }
}

// UI Automation can block in another process. Bound the caller's wait
// and discard discoveries arriving after the request expired.
pub fn press(bar: HWND, pid: u32) -> Result<HWND, String> {
    let raw = bar.0 as isize;
    let deadline = Instant::now() + Duration::from_millis(1250);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("tray-chevron".into())
        .spawn(move || unsafe {
            let bar = HWND(raw as _);
            let initialized = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            let result = (|| -> Result<(), String> {
                let uia: IUIAutomation2 =
                    CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
                        .map_err(|e| format!("UI Automation: {e}"))?;
                let _ = uia.SetConnectionTimeout(300);
                let _ = uia.SetTransactionTimeout(400);
                let mut roots = Vec::<HWND>::new();
                let _ =
                    EnumChildWindows(Some(bar), Some(bridge), LPARAM((&raw mut roots) as isize));
                roots.push(bar);
                let mut reason = format!("no chevron in {} UIA roots", roots.len());
                for root in roots {
                    if owner(root) != pid {
                        continue;
                    }
                    let button = match find(&uia, root) {
                        Ok(Some(button)) => button,
                        Ok(None) => continue,
                        Err(e) => {
                            reason = format!("tray lookup: {e}");
                            continue;
                        }
                    };
                    let invoke = button
                        .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                        .map_err(|e| format!("chevron Invoke unavailable: {e}"))?;
                    if owner(bar) != pid || !IsWindowVisible(bar).as_bool() {
                        return Err("taskbar hidden again before Invoke".into());
                    }
                    if Instant::now() >= deadline {
                        return Err("chevron lookup expired".into());
                    }
                    return invoke.Invoke().map_err(|e| format!("chevron Invoke: {e}"));
                }
                Err(reason)
            })();
            if initialized {
                CoUninitialize();
            }
            let _ = tx.send(result);
        })
        .map_err(|e| e.to_string())?;
    rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| "UI Automation timed out")??;
    let until = Instant::now() + Duration::from_millis(550);
    loop {
        if let Some(window) = list(pid) {
            return Ok(window);
        }
        if Instant::now() >= until {
            return Err("Invoke returned but no visible Explorer list appeared".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
