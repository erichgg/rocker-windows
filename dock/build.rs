fn main() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    #[cfg(feature = "released")]
    add_product_info();
    // Match Rocker's static_vcruntime settings. See app/build.rs and THIRD-PARTY.md in the source package.
    for out in ["libvcruntimed", "vcruntime", "vcruntimed", "libcmtd", "msvcrt", "msvcrtd", "libucrt", "libucrtd"] {
        println!("cargo:rustc-link-arg-bins=/NODEFAULTLIB:{out}.lib");
    }
    for used in ["libcmt", "libvcruntime", "ucrt"] {
        println!("cargo:rustc-link-arg-bins=/DEFAULTLIB:{used}.lib");
    }
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
}

// Signing services identify all executables by the same product and release.
// The dock crate has its own package version, independent of the app.
#[cfg(feature = "released")]
fn add_product_info() {
    use winresource::{VersionInfo, WindowsResource};
    const MANIFEST: &str = "../app/Cargo.toml";
    println!("cargo:rerun-if-changed={MANIFEST}");
    let manifest = std::fs::read_to_string(MANIFEST).expect("read the Rocker release version");
    let version = manifest.lines().skip_while(|s| s.trim() != "[package]").skip(1)
        .take_while(|s| !s.trim_start().starts_with('['))
        .filter_map(|s| s.split_once('='))
        .find(|(key, _)| key.trim() == "version")
        .expect("Rocker package version").1.trim().trim_matches('"');
    let mut parts = version.split('.');
    let mut numeric = 0u64;
    for shift in [48, 32, 16] {
        let part: u16 = parts.next().expect("major.minor.patch").parse().expect("numeric version");
        numeric |= u64::from(part) << shift;
    }
    assert!(parts.next().is_none(), "expected major.minor.patch");
    WindowsResource::new()
        .set("ProductName", "Rocker")
        .set("FileDescription", "Rocker taskbar")
        .set("OriginalFilename", "rocker-dock.exe")
        .set("InternalName", "rocker-dock")
        .set("ProductVersion", version)
        .set("FileVersion", version)
        .set("LegalCopyright", "")
        .set_version_info(VersionInfo::PRODUCTVERSION, numeric)
        .set_version_info(VersionInfo::FILEVERSION, numeric)
        .compile_for("rocker-dock")
        .expect("embed Rocker taskbar version");
}
