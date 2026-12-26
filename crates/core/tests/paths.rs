//! Moving the data folder (its own test binary: it points the user folders at a temporary one).

use pandeh_core::paths;
use std::fs;

#[test]
fn the_data_folder_moves_at_the_next_start_and_back() {
    let tmp = tempfile::tempdir().unwrap();
    // SAFETY: this binary runs only this test, on one thread, before anything reads them.
    // Each system's user folder (Windows, Linux, macOS) points into the temporary one.
    unsafe {
        std::env::set_var("LOCALAPPDATA", tmp.path());
        std::env::set_var("XDG_DATA_HOME", tmp.path());
        std::env::set_var("HOME", tmp.path());
        std::env::remove_var("PANDEH_DATA");
    }
    let standard = paths::standard_dir();
    assert!(
        standard.starts_with(tmp.path()) && standard.ends_with("PandEH"),
        "{standard:?}"
    );
    assert_eq!(paths::data_dir(), standard);
    fs::create_dir_all(standard.join("thumbs/ab")).unwrap();
    fs::write(standard.join("library.db"), b"db").unwrap();
    fs::write(standard.join("thumbs/ab/x.webp"), b"thumb").unwrap();

    // Nothing waiting: nothing happens.
    assert_eq!(paths::apply_pending_move().unwrap(), None);

    let fast = tmp.path().join("nvme").join("PandEH");
    paths::request_move(&fast).unwrap();
    assert_eq!(paths::pending_move(), Some(fast.clone()));
    assert_eq!(paths::data_dir(), standard, "not until the next start");
    assert_eq!(paths::apply_pending_move().unwrap(), Some(fast.clone()));
    assert_eq!(paths::data_dir(), fast);
    assert_eq!(fs::read(fast.join("library.db")).unwrap(), b"db");
    assert_eq!(fs::read(fast.join("thumbs/ab/x.webp")).unwrap(), b"thumb");
    assert!(!standard.join("library.db").exists() && !standard.join("thumbs").exists());
    assert!(paths::location_file().exists() && paths::pending_move().is_none());

    // And back to the standard place: the choice is forgotten.
    paths::request_move(&standard).unwrap();
    paths::apply_pending_move().unwrap();
    assert_eq!(paths::data_dir(), standard);
    assert!(standard.join("library.db").exists() && !fast.join("library.db").exists());
    assert!(!paths::location_file().exists());
}
