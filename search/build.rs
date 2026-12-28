fn main() {
    println!("cargo:rerun-if-env-changed=ROCKER_PUBLIC_BUILD");
    let profile = std::path::Path::new("private-roots.txt");
    let pins = std::path::Path::new("private-pins.txt");
    let mut defaults = String::from("File Explorer;Settings");
    let mut local_projects = false;
    let mut roots = Vec::new();
    let mut archive = "";
    let text;
    if std::env::var_os("ROCKER_PUBLIC_BUILD").is_none() && profile.try_exists().expect("check search profile") {
        println!("cargo:rerun-if-changed=private-roots.txt");
        local_projects = true;
        if pins.try_exists().expect("check local pins") {
            println!("cargo:rerun-if-changed=private-pins.txt");
            let text = std::fs::read_to_string(pins).expect("read local pins");
            let names: Vec<_> = text.lines().filter(|n| !n.is_empty()).collect();
            assert!(names.len() < 8 && names.iter().all(|n| !n.contains(';') && !n.chars().any(char::is_control)));
            defaults = names.join(";");
        }
        text = std::fs::read_to_string(profile).expect("read search profile");
        for line in text.lines().filter(|line| !line.is_empty()) {
            let name = if let Some(name) = line.strip_prefix("archive=") {
                assert!(archive.is_empty(), "only one archive root is supported");
                archive = name;
                name
            } else { line };
            assert!(name != "." && name != ".." && !name.is_empty()
                && !name.contains(['/', '\\', ':', ';']) && !name.chars().any(char::is_control),
                "search roots must be single folder names");
            roots.push(name);
        }
    }
    println!("cargo:rustc-env=ROCKER_HOME_ROOTS={}", roots.join(";"));
    println!("cargo:rustc-env=ROCKER_START_PINS={defaults}");
    println!("cargo:rustc-env=ROCKER_LOCAL_PROJECTS={local_projects}");
    println!("cargo:rustc-env=ROCKER_ARCHIVE_ROOT={archive}");
    slint_build::compile("ui/windows.slint").expect("the window's .slint file has a mistake in it");
}
