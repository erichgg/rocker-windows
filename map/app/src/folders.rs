//! Project roots shared by the map and the local Library.
use crate::Main;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::{System::Com::*, UI::Shell::*};

pub fn roots() -> Vec<PathBuf> {
    collect::folders().unwrap_or_default()
}

fn sync(ui: &Main) {
    let paths = collect::folders().unwrap_or_else(|_| {
        ui.set_folder_error("Couldn't read the folder list.".into());
        vec![]
    });
    let labels: Vec<SharedString> = paths.iter().map(|p| p.to_string_lossy().as_ref().into()).collect();
    ui.set_folder_names(ModelRc::new(VecModel::from(labels)));
}

fn changed(ui: &Main, result: std::io::Result<()>) {
    if let Err(e) = result {
        ui.set_folder_error(format!("Couldn't update folders. {e}").into());
        ui.set_folders_open(true);
        return;
    }
    ui.set_folder_error("".into());
    sync(ui);
    collect::check_now();
    crate::library::folders_changed(ui);
}

pub fn bind(ui: &Main) {
    sync(ui);
    let u = ui.as_weak();
    ui.on_add_folder(move || { if let Some(ui) = u.upgrade() { choose(&ui); } });
    let u = ui.as_weak();
    ui.on_remove_folder(move |label| {
        if let Some(ui) = u.upgrade() {
            let path = roots().into_iter().find(|p| p.to_string_lossy() == label.as_str());
            if let Some(p) = path { changed(&ui, collect::remove_folder(&p)); }
        }
    });
}

static OPEN: AtomicBool = AtomicBool::new(false);
pub fn choose(ui: &Main) {
    if OPEN.swap(true, Ordering::AcqRel) { return; }
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let selected = pick();
        OPEN.store(false, Ordering::Release);
        let _ = weak.upgrade_in_event_loop(move |ui| match selected {
            Ok(Some(path)) => changed(&ui, collect::add_folder(&path)),
            Ok(None) => (),
            Err(_) => {
                ui.set_folder_error("Windows couldn't open the folder picker.".into());
                ui.set_folders_open(true);
            }
        });
    });
}

fn pick() -> windows::core::Result<Option<PathBuf>> {
    // SAFETY: the dialog and every interface it returns stay on this STA.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = dialog();
        CoUninitialize();
        result
    }
}

fn dialog() -> windows::core::Result<Option<PathBuf>> {
    // SAFETY: this thread owns the dialog. The shell returns a task-allocated string.
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_DONTADDTORECENT)?;
        dialog.SetTitle(windows::core::w!("Choose a project folder for Map and Library"))?;
        if let Err(e) = dialog.Show(crate::ready::map_window()) {
            if e.code() == windows::core::HRESULT::from_win32(windows::Win32::Foundation::ERROR_CANCELLED.0) { return Ok(None); }
            return Err(e);
        }
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        use std::os::windows::ffi::OsStringExt;
        let picked = std::ffi::OsString::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.0.cast()));
        Ok(Some(PathBuf::from(picked)))
    }
}
