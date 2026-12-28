//! Script output contains preferences and results, never the contents of diagnostics.
use desk_control::{
    engine::Engine,
    error::{Error, Result},
    place, settings, takeover,
};
use serde_json::json;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const TOOLS: [&str; 7] = ["pc", "search", "clipboard", "mic", "volume", "disk", "apps"];

fn diagnostic(tool: &str) -> &'static str {
    // Each child enforces its own time limit (120 seconds for Search, 20 for the others).
    let Ok(exe) = std::env::current_exe() else {
        return "unavailable";
    };
    let result = Command::new(exe.with_file_name("rocker.exe"))
        .args(["--check", tool])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match result.map(|s| s.code()) {
        Ok(Some(0)) => "ok",
        Ok(Some(75)) => "busy",
        // window::NOT_SET_UP. A new PC has no saved scans yet, and nothing is wrong with it.
        Ok(Some(78)) => "not set up",
        Ok(_) => "failed",
        Err(_) => "unavailable",
    }
}

pub fn report(engine: &Engine, check: Option<&str>) -> Result<bool> {
    if let Some(name) = check {
        if name != "all" && !TOOLS.contains(&name) {
            return Err(Error::Invalid(
                "Choose pc, search, clipboard, mic, volume, disk, apps, or all".into(),
            ));
        }
        if engine.home() != settings::find_home() {
            return Err(Error::Invalid(
                "Diagnostics require the default profile".into(),
            ));
        }
    }
    let (tray, window) = takeover::visible_state();
    let mut result = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "installation": if place::protected() { "program-files" } else { "portable" },
        "tray_running": tray, "window_open": window, "ok": false,
    });
    if let Ok(s) = engine.settings() {
        result["tools"] = json!({
            "search": s.search, "space_preview": s.space_preview, "mic": s.mic,
            "disk_history": s.disk_scans.is_some(), "apps": s.show_apps(),
            "clipboard": desk_clipboard::keep::Settings::enabled_in(&engine.home().join("clips")),
        });
        result["start_with_windows"] = json!(s.sign_in);
        result["stay_in_tray"] = json!(s.stay);
        result["ok"] = json!(true);
        if let Some(name) = check {
            if takeover::is_admin() {
                result["ok"] = json!(false);
                result["next"] = json!("Run diagnostics from a standard Windows session.");
            } else {
                for tool in TOOLS.into_iter().filter(|&t| name == "all" || name == t) {
                    let outcome = diagnostic(tool);
                    result["checks"][tool] = json!(outcome);
                    if !matches!(outcome, "ok" | "not set up") {
                        result["ok"] = json!(false);
                        result["next"] =
                            json!("Retry the named check with rocker.exe beside rocker-cli.exe.");
                    }
                }
            }
        }
    } else {
        result["error"] = json!("Could not read settings.");
        result["next"] = json!("Check settings.json, then run rocker-cli status --json again.");
    }
    if let Some(registered) = place::registered() {
        result["registered"] = json!(registered);
        if !registered && result["ok"] == true {
            result["ok"] = json!(false);
            result["next"] = json!("Check Installed apps registration with install.ps1 -DryRun -Json.");
        }
    }
    println!("{result}");
    Ok(result["ok"] == true)
}
