//! A library folder that was moved after it was added.

/// The library moved (Settings → Library → the folder's new place): what reads or renames a
/// gallery's files goes to where it is now, not to where the folder was first added.
#[test]
fn a_moved_library_is_read_and_renamed_where_it_is_now() {
    let tmp = tempfile::tempdir().unwrap();
    let (old, now) = (tmp.path().join("old"), tmp.path().join("now"));
    for dir in [&old, &now] {
        std::fs::create_dir_all(dir.join("Harbor Lights")).unwrap();
    }
    // The copy left behind at the old place holds something else.
    std::fs::write(old.join("Harbor Lights/a.jpg"), b"old").unwrap();
    std::fs::write(now.join("Harbor Lights/a.jpg"), b"abc").unwrap();
    let conn = pandeh_core::db::open(&tmp.path().join("index.db")).unwrap();
    let role = pandeh_core::db::RootRole::Library;
    let root = pandeh_core::db::add_root(&conn, "library", old.to_str().unwrap(), role).unwrap();
    conn.execute(
        "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at)
         VALUES (?1, 'Harbor Lights', 'Harbor Lights', 'Harbor Lights', 'x', 1, 3, 0, 0)",
        [root],
    )
    .unwrap();
    let id = conn.last_insert_rowid();
    conn.execute("INSERT INTO pages(gallery_id, idx, filename, width, height, size_bytes, mtime) VALUES (?1, 0, 'a.jpg', 1, 1, 3, 0)", [id]).unwrap();
    pandeh_core::db::set_root_path(&conn, root, now.to_str().unwrap()).unwrap();

    let abc = "a9993e364706816aba3e25717850c26c9cd0d89d";
    let cover = pandeh_core::filehash::cover_sha1(&conn, id).unwrap();
    assert_eq!(cover.as_deref(), Some(abc));
    let pages = pandeh_core::filehash::page_sha1s(&conn, id).unwrap();
    assert_eq!(
        pages.unwrap(),
        [("a.jpg".to_string(), Some(abc.to_string()))]
    );
    pandeh_core::rename::rename_by_hand(&conn, id, "Harbor Lights 2").unwrap();
    assert!(now.join("Harbor Lights 2/a.jpg").exists());
    assert!(old.join("Harbor Lights/a.jpg").exists());
}
