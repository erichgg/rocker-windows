fn main() {
    slint_build::compile("ui/app.slint").unwrap();
    #[cfg(windows)]
    {
        icon();
        late();
    }
}

/// Windows loads these when they're first used. Loaded with the program, they'd hold up the picture it opens with,
/// which needs none of them.
#[cfg(windows)]
fn late() {
    for l in ["advapi32", "combase", "comctl32", "dwrite", "dxgi", "imm32", "iphlpapi", "ole32", "oleaut32", "opengl32", "psapi", "setupapi", "shell32", "shlwapi", "uxtheme", "winhttp", "winsqlite3"] {
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{l}.dll");
    }
    println!("cargo:rustc-link-arg-bins=delayimp.lib");
}

#[cfg(windows)]
fn icon() {
    use std::{env, fs, os::windows::process::CommandExt, path::PathBuf, process::Command};
    println!("cargo:rerun-if-changed=ui/map.ico");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let file = out.join("map.rc");
    let resource = out.join("map.res");
    let version = env!("CARGO_PKG_VERSION");
    let fields = format!("{},0", version.replace('.', ","));
    fs::write(&file, format!(r#"1 ICON "ui/map.ico"
1 VERSIONINFO
FILEVERSION {fields}
PRODUCTVERSION {fields}
FILEOS 0x40004
FILETYPE 1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "ProductName", "Rocker\0"
      VALUE "FileDescription", "Rocker Map\0"
      VALUE "OriginalFilename", "Rocker Map.exe\0"
      VALUE "FileVersion", "{version}\0"
      VALUE "ProductVersion", "{version}\0"
      VALUE "Comments", "Rocker public build\0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 1200
  END
END
"#)).unwrap();
    let kits = PathBuf::from(env::var_os("ProgramFiles(x86)").unwrap()).join("Windows Kits/10/bin");
    let rc = fs::read_dir(kits).into_iter().flatten().flatten()
        .map(|d| d.path().join("x64/rc.exe")).filter(|p| p.is_file()).max().unwrap_or("rc.exe".into());
    let status = Command::new(rc).creation_flags(0x08000000)
        .args(["/nologo", "/fo"]).arg(&resource).arg(&file).status().expect("Windows SDK resource compiler");
    assert!(status.success(), "embedding the map icon");
    println!("cargo:rustc-link-arg-bins={}", resource.display());
}
