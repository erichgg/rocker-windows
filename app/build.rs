use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

fn graph_palette_source(text: &str) -> io::Result<String> {
    let mut names = Vec::new();
    for name in text.lines() {
        // Keep the remaining graph colours available for other bands.
        if names.len() == 4 || name.is_empty() || name.trim() != name || name.chars().any(char::is_control) || names.contains(&name) {
            return Err(io::Error::new(ErrorKind::InvalidData, "the graph palette needs up to four distinct app names, one per line"));
        }
        names.push(name);
    }
    Ok(format!("const PICKED: &[&str] = &{names:?};\n"))
}

fn write_graph_palette(profile: &Path, output: &Path, public: bool) -> io::Result<()> {
    let mut text = String::new();
    if !public {
        match std::fs::read_to_string(profile) {
            Ok(contents) => {
                println!("cargo:rerun-if-changed={}", profile.display());
                text = contents;
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    std::fs::write(output, graph_palette_source(&text)?)
}

fn main() {
    println!("cargo:rerun-if-env-changed=ROCKER_PUBLIC_BUILD");
    let public = std::env::var_os("CARGO_FEATURE_JOBS").is_none();
    // Keep direct Cargo invocations and custom build.ps1 commands inside the exported scope.
    let exported = include_str!("build.ps1").lines().any(|line| line == "$publicPackage = $true # public export switch");
    assert!(public || (!exported && std::env::var_os("ROCKER_PUBLIC_BUILD").is_none()), "the jobs feature is private");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    write_graph_palette(
        Path::new("private-palette.txt"),
        &out.join("graph-palette.rs"),
        public,
    ).expect("prepare the app graph palette");

    // DESK_MAP=FILE makes the linker write down where every function ended up, which is how each library's share of the
    // program is counted: app/tests/sizes.py. It changes nothing in the program itself.
    println!("cargo:rerun-if-env-changed=DESK_MAP");
    if let Some(map) = std::env::var_os("DESK_MAP") {
        println!("cargo:rustc-link-arg-bin=rocker=/MAP:{}", map.display());
    }
    // Microsoft's C++ runtime is built into the program, so it starts on a PC that has never had it installed. The other
    // half of the C runtime (ucrtbase.dll) has been part of Windows itself since Windows 10, so it stays outside and the
    // program stays small. The eleven linker settings are the ones the static_vcruntime project worked out
    // (github.com/ChrisDenton/static_vcruntime, MIT, Apache 2.0, or Zlib): see THIRD-PARTY.md in the source package. They're given here,
    // not in build.ps1, because a build without that file must come out the same. app/tests/program.rs reads the
    // finished program and fails if it asks for the runtime again.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        for out in ["libvcruntimed", "vcruntime", "vcruntimed", "libcmtd", "msvcrt", "msvcrtd", "libucrt", "libucrtd"] {
            println!("cargo:rustc-link-arg-bins=/NODEFAULTLIB:{out}.lib");
        }
        for used in ["libcmt", "libvcruntime", "ucrt"] {
            println!("cargo:rustc-link-arg-bins=/DEFAULTLIB:{used}.lib");
        }
    }
    // Names and types of every part, so src/try_it.rs can find them. Never in the program he runs.
    // The tray panel's part that's only in the private build. Its file isn't in the public copy, so an empty one goes in.
    let waiting = Path::new(env!("CARGO_MANIFEST_DIR")).join(if public { "ui/no-waiting.slint" } else { "ui/private-waiting.slint" });
    let config = slint_build::CompilerConfiguration::new()
        .with_debug_info(std::env::var_os("CARGO_FEATURE_TRY").is_some())
        .with_library_paths([("waiting".to_string(), waiting)].into());
    slint_build::compile_with_config("ui/window.slint", config).expect("the window's .slint file has a mistake in it");
    // Without this, a new logo wouldn't reach the program until something else changed too.
    // Keep the first two IDs stable for pinned shortcuts. install.ps1 uses zero-based
    // indexes into this list for each tool in the Rocker Start menu.
    let icons = [
        "brand/icon.ico", "brand/icon-on-light.ico", "brand/taskmanager.ico", "brand/disk.ico",
        "brand/search.ico", "brand/clipboard.ico", "brand/volume.ico", "brand/mic.ico",
    ];
    for icon in icons {
        println!("cargo:rerun-if-changed={icon}");
    }
    // The DLLs each program is linked to come from Windows' own folder only, never from beside the program. From wisp
    // (MIT, see THIRD-PARTY.md in the source package). place.rs does the same for the ones asked for by name while it runs.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
    // Only the main program supplies the six tool icons to Start menu shortcuts.
    for binary in ["rocker", "rocker-cli", "rocker-starter"] {
        if public && binary == "rocker-starter" {
            continue;
        }
        let mut resources = winresource::WindowsResource::new();
        if public {
            // Checked by the installer for both binaries, including -NoBuild and rollback.
            resources.set("Comments", "Rocker public build");
        }
        let count = if binary == "rocker" { icons.len() } else { 2 };
        for (i, icon) in icons[..count].iter().enumerate() {
            resources.set_icon_with_id(icon, &(i + 1).to_string());
        }
        resources
            .set("ProductName", "Rocker")
            .set("FileDescription", "Rocker")
            .set("InternalName", "Rocker")
            .set("OriginalFilename", "Rocker.exe")
            .set("LegalCopyright", "")
            .compile_for(binary)
            .expect("adding the icon failed");
    }
}
