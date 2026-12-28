//! Keep this in its own test process. Windows changes the entire process's window station.
#[test]
fn restoring_a_clip_blocks_windows_history_and_sync() {
    let results = desk_clipboard::check::isolated_copies();
    for (name, result) in &results {
        if let Err(error) = result {
            panic!("{name}: {error}");
        }
    }
    assert!(results.iter().any(|(name, _)| *name == "Putting it back"));
}
