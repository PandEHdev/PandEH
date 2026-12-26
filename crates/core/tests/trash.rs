//! Removing files into the hidden trash folder on a share.

use pandeh_core::trash::{self, DeleteMode, TRASH_DIR};
use std::fs;

#[test]
fn files_go_to_a_hidden_trash_folder_without_starting_programs() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("Gallery")).unwrap();
    for name in ["1.png", "2.png", "3.png"] {
        fs::write(root.join("Gallery").join(name), b"x").unwrap();
    }
    for name in ["1.png", "2.png", "3.png"] {
        trash::remove_file(
            root,
            &root.join("Gallery").join(name),
            DeleteMode::TrashFolder,
            7,
        )
        .unwrap();
    }
    let dir = root.join(TRASH_DIR);
    let moved: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(moved.len(), 3, "{moved:?}");
    assert!(moved.iter().all(|n| n.contains("-7-")), "{moved:?}");
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        assert_ne!(
            fs::metadata(&dir).unwrap().file_attributes() & FILE_ATTRIBUTE_HIDDEN,
            0,
            "the trash folder is hidden"
        );
    }
    // Nothing outside the root.
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("x.png"), b"x").unwrap();
    assert!(trash::remove_file(
        root,
        &outside.path().join("x.png"),
        DeleteMode::TrashFolder,
        7
    )
    .is_err());
}
