//! Scanner behaviour against real temporary directories. Page files are
//! junk bytes: scans never decode.

use pandeh_core::rusqlite::Connection;
use pandeh_core::{db, query, scan};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

fn make_gallery(dir: &Path, pages: &[(&str, usize)]) {
    fs::create_dir_all(dir).unwrap();
    for (name, size) in pages {
        fs::write(dir.join(name), vec![7u8; *size]).unwrap();
    }
}

fn run(conn: &mut Connection) -> scan::ScanReport {
    let r = scan::scan_all(
        conn,
        &scan::ScanOptions::default(),
        &Arc::new(scan::ScanProgress::default()),
    )
    .unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    r
}

fn id_of(conn: &Connection, folder: &str) -> i64 {
    conn.query_row(
        "SELECT id FROM galleries WHERE folder_name=?1",
        [folder],
        |r| r.get(0),
    )
    .unwrap()
}

fn setup() -> (tempfile::TempDir, Connection) {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir_all(tmp.path().join("library")).unwrap();
    fs::create_dir_all(tmp.path().join("inbox")).unwrap();
    let conn = db::open(&tmp.path().join("index.db")).unwrap();
    db::add_root(
        &conn,
        "library",
        tmp.path().join("library").to_str().unwrap(),
        db::RootRole::Library,
    )
    .unwrap();
    db::add_root(
        &conn,
        "inbox",
        tmp.path().join("inbox").to_str().unwrap(),
        db::RootRole::Inbox,
    )
    .unwrap();
    (tmp, conn)
}

#[test]
fn indexes_with_natural_page_order_and_skips_unchanged() {
    let (tmp, mut conn) = setup();
    let lib = tmp.path().join("library");
    make_gallery(
        &lib.join("Alpha"),
        &[
            ("10.jpg", 100),
            ("2.jpg", 20),
            ("1.jpg", 10),
            ("notes.txt", 5),
        ],
    );
    make_gallery(&lib.join("Beta"), &[("a.png", 1), ("b.png", 2)]);
    fs::create_dir_all(lib.join("Empty")).unwrap();

    let r = run(&mut conn);
    assert_eq!((r.added, r.dirs_listed), (2, 5)); // 2 roots + Alpha + Beta + Empty
    let g = query::gallery(&conn, id_of(&conn, "Alpha"))
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            g.page_count,
            g.size_bytes,
            g.title.as_str(),
            g.path.as_str()
        ),
        (3, 130, "Alpha", "Alpha")
    );
    let names: Vec<String> = query::pages(&conn, g.id)
        .unwrap()
        .into_iter()
        .map(|p| p.filename)
        .collect();
    assert_eq!(names, ["1.jpg", "2.jpg", "10.jpg"]);

    // Nothing changed: only the two roots are listed again.
    let r = run(&mut conn);
    assert_eq!(
        (r.added, r.updated, r.moved, r.missing, r.dirs_listed),
        (0, 0, 0, 0, 2)
    );
    assert!(r.changed.is_empty());
    assert_eq!(r.galleries_seen, 2);
}

#[test]
fn rename_and_inbox_move_keep_identity() {
    let (tmp, mut conn) = setup();
    let (lib, inbox) = (tmp.path().join("library"), tmp.path().join("inbox"));
    make_gallery(&lib.join("Old Name"), &[("1.jpg", 11), ("2.jpg", 22)]);
    make_gallery(&inbox.join("Unread"), &[("1.jpg", 33), ("2.jpg", 44)]);
    run(&mut conn);
    let (renamed, moved) = (id_of(&conn, "Old Name"), id_of(&conn, "Unread"));
    conn.execute(
        "INSERT INTO tags(namespace, name) VALUES ('artist', 'someone')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO gallery_tags(gallery_id, tag_id) VALUES (?1, 1), (?2, 1)",
        [renamed, moved],
    )
    .unwrap();
    conn.execute(
        "UPDATE galleries SET favorite=1, last_page=1 WHERE id IN (?1, ?2)",
        [renamed, moved],
    )
    .unwrap();

    fs::rename(lib.join("Old Name"), lib.join("New Name")).unwrap();
    fs::rename(inbox.join("Unread"), lib.join("Unread")).unwrap();
    let r = run(&mut conn);
    assert_eq!((r.added, r.moved, r.missing), (0, 2, 0));

    let g = query::gallery(&conn, renamed).unwrap().unwrap();
    assert_eq!(
        (
            g.folder_name.as_str(),
            g.title.as_str(),
            g.favorite,
            g.last_page
        ),
        ("New Name", "New Name", true, 1)
    );
    let g = query::gallery(&conn, moved).unwrap().unwrap();
    assert_eq!(
        (g.root_id, g.path.as_str(), g.favorite),
        (1, "Unread", true)
    );
    let tags: i64 = conn
        .query_row("SELECT COUNT(*) FROM gallery_tags", [], |r| r.get(0))
        .unwrap();
    assert_eq!(tags, 2);
    assert_eq!(query::count_galleries(&conn).unwrap(), 2);

    // A user-edited title survives a rename.
    pandeh_core::tags::set_title(&conn, renamed, "My Title").unwrap();
    fs::rename(lib.join("New Name"), lib.join("Newer Name")).unwrap();
    run(&mut conn);
    let g = query::gallery(&conn, renamed).unwrap().unwrap();
    assert_eq!(
        (g.folder_name.as_str(), g.title.as_str()),
        ("Newer Name", "My Title")
    );
}

#[test]
fn deleted_is_missing_then_restored_and_copies_are_duplicates() {
    let (tmp, mut conn) = setup();
    let lib = tmp.path().join("library");
    make_gallery(&lib.join("Keep"), &[("1.jpg", 5)]);
    make_gallery(&lib.join("Gone"), &[("1.jpg", 6), ("2.jpg", 7)]);
    run(&mut conn);
    let gone = id_of(&conn, "Gone");

    fs::remove_dir_all(lib.join("Gone")).unwrap();
    let r = run(&mut conn);
    assert_eq!(r.missing, 1);
    assert!(query::gallery(&conn, gone).unwrap().unwrap().missing);
    assert_eq!(query::count_galleries(&conn).unwrap(), 1);

    // It comes back under another name: same row, no longer missing.
    make_gallery(&lib.join("Back"), &[("1.jpg", 6), ("2.jpg", 7)]);
    let r = run(&mut conn);
    assert_eq!((r.added, r.moved), (0, 1));
    let g = query::gallery(&conn, gone).unwrap().unwrap();
    assert!(!g.missing && g.folder_name == "Back");

    // A copy of a gallery that still exists is a separate, duplicate gallery.
    make_gallery(&lib.join("Keep copy"), &[("1.jpg", 5)]);
    let r = run(&mut conn);
    assert_eq!((r.added, r.moved), (1, 0));
    let same: i64 = conn
        .query_row("SELECT COUNT(*) FROM galleries WHERE fingerprint=(SELECT fingerprint FROM galleries WHERE folder_name='Keep')", [], |r| r.get(0))
        .unwrap();
    assert_eq!(same, 2);
}

#[test]
fn changed_contents_update_in_place() {
    let (tmp, mut conn) = setup();
    let lib = tmp.path().join("library");
    make_gallery(&lib.join("Grows"), &[("1.jpg", 5)]);
    run(&mut conn);
    let id = id_of(&conn, "Grows");
    conn.execute("UPDATE galleries SET rating=5 WHERE id=?1", [id])
        .unwrap();

    std::thread::sleep(std::time::Duration::from_millis(20));
    make_gallery(&lib.join("Grows"), &[("2.jpg", 9)]);
    let r = run(&mut conn);
    assert_eq!((r.added, r.updated), (0, 1));
    // Reported, so the app drops what it holds in memory by page number for it.
    assert_eq!(r.changed, vec![id]);
    let g = query::gallery(&conn, id).unwrap().unwrap();
    assert_eq!((g.page_count, g.size_bytes, g.rating), (2, 14, 5.0));
}

#[test]
fn a_page_overwritten_in_place_is_read_again_when_asked() {
    let (tmp, mut conn) = setup();
    let dir = tmp.path().join("library").join("Redrawn");
    make_gallery(&dir, &[("1.jpg", 5), ("2.jpg", 6)]);
    run(&mut conn);
    let id = id_of(&conn, "Redrawn");
    let pages = |c: &Connection| {
        query::pages(c, id)
            .unwrap()
            .iter()
            .map(|p| (p.size_bytes, p.mtime))
            .collect::<Vec<_>>()
    };
    let before = pages(&conn);
    // The same size, so that only the page's own date tells.
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(dir.join("1.jpg"), [9u8; 5]).unwrap();
    scan::look_again(&conn, id).unwrap();
    let r = run(&mut conn);
    assert_eq!((r.added, r.changed), (0, vec![id]));
    let after = pages(&conn);
    assert_eq!(after[0].0, before[0].0);
    assert!(after[0].1 > before[0].1);
    assert_eq!(after[1], before[1]);
    // Once read, it is unchanged again.
    assert_eq!(run(&mut conn).updated, 0);
}

#[test]
fn an_inbox_inside_the_main_folder_is_not_listed_twice() {
    let tmp = tempfile::tempdir().unwrap();
    let main = tmp.path().join("Galleries");
    make_gallery(&main.join("Read one"), &[("1.jpg", 5)]);
    make_gallery(&main.join("Unread").join("New one"), &[("1.jpg", 6)]);
    make_gallery(&main.join("Unread").join("New two"), &[("1.jpg", 7)]);
    let mut conn = db::open(&tmp.path().join("index.db")).unwrap();
    let main_id = db::add_root(
        &conn,
        "library",
        main.to_str().unwrap(),
        db::RootRole::Library,
    )
    .unwrap();
    // Written with different case and a trailing separator, as a user might type it.
    let inbox_path = format!(
        "{}{}",
        main.join(if cfg!(windows) { "unread" } else { "Unread" })
            .display(),
        std::path::MAIN_SEPARATOR
    );
    let inbox_id = db::add_root(&conn, "inbox", &inbox_path, db::RootRole::Inbox).unwrap();

    let r = run(&mut conn);
    assert_eq!(r.added, 3);
    assert_eq!(query::count_galleries(&conn).unwrap(), 3);
    let root_of = |c: &Connection, name: &str| -> i64 {
        c.query_row(
            "SELECT root_id FROM galleries WHERE folder_name=?1",
            [name],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(
        (
            root_of(&conn, "Read one"),
            root_of(&conn, "New one"),
            root_of(&conn, "New two")
        ),
        (main_id, inbox_id, inbox_id)
    );
    let r = run(&mut conn);
    assert_eq!(
        (r.added, r.moved, r.missing, r.galleries_seen),
        (0, 0, 0, 3)
    );

    // Reading one and moving it up into the main folder keeps its identity.
    let id = id_of(&conn, "New one");
    conn.execute("UPDATE galleries SET rating=4 WHERE id=?1", [id])
        .unwrap();
    fs::rename(main.join("Unread").join("New one"), main.join("New one")).unwrap();
    let r = run(&mut conn);
    assert_eq!((r.added, r.moved, r.missing), (0, 1, 0));
    let g = query::gallery(&conn, id).unwrap().unwrap();
    assert_eq!((g.root_id, g.rating), (main_id, 4.0));
    assert_eq!(query::count_galleries(&conn).unwrap(), 3);
}

#[test]
fn moved_root_keeps_its_galleries() {
    let (tmp, mut conn) = setup();
    make_gallery(
        &tmp.path().join("library").join("Artist").join("A"),
        &[("1.jpg", 5), ("2.jpg", 6)],
    );
    run(&mut conn);
    let before = id_of(&conn, "A");
    conn.execute("UPDATE galleries SET rating=4 WHERE id=?1", [before])
        .unwrap();
    // The whole folder moves to a new share.
    let new = tmp.path().join("share").join("library");
    fs::create_dir_all(new.parent().unwrap()).unwrap();
    fs::rename(tmp.path().join("library"), &new).unwrap();
    db::set_root_path(&conn, 1, new.to_str().unwrap()).unwrap();
    let r = run(&mut conn);
    assert_eq!((r.added, r.missing), (0, 0));
    assert_eq!(id_of(&conn, "A"), before);
    let (rating, missing): (i64, i64) = conn
        .query_row(
            "SELECT rating, missing FROM galleries WHERE id=?1",
            [before],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((rating, missing), (4, 0));
}

#[test]
fn offline_root_is_not_missing() {
    let (tmp, mut conn) = setup();
    make_gallery(&tmp.path().join("inbox").join("A"), &[("1.jpg", 5)]);
    run(&mut conn);
    db::set_root_path(&conn, 2, tmp.path().join("unplugged").to_str().unwrap()).unwrap();
    let r = run(&mut conn);
    assert_eq!((r.missing, r.roots_offline.len()), (0, 1));
    assert_eq!(query::count_galleries(&conn).unwrap(), 1);
}

#[test]
fn nested_layout_and_changes_below_unchanged_parents() {
    let (tmp, mut conn) = setup();
    let lib = tmp.path().join("library");
    make_gallery(&lib.join("artist").join("One"), &[("1.jpg", 5)]);
    make_gallery(&lib.join("artist").join("Two"), &[("1.jpg", 6)]);
    let r = run(&mut conn);
    assert_eq!(r.added, 2);
    assert_eq!(
        query::gallery(&conn, id_of(&conn, "One"))
            .unwrap()
            .unwrap()
            .path,
        "artist/One"
    );

    // Adding a page changes only the gallery folder's mtime, not `artist`'s.
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(lib.join("artist").join("One").join("2.jpg"), [0u8; 3]).unwrap();
    let r = run(&mut conn);
    assert_eq!((r.updated, r.missing, r.galleries_seen), (1, 0, 2));
    assert_eq!(
        query::gallery(&conn, id_of(&conn, "One"))
            .unwrap()
            .unwrap()
            .page_count,
        2
    );
}

#[test]
fn archive_shares_identity_with_its_folder() {
    let (tmp, mut conn) = setup();
    let lib = tmp.path().join("library");
    make_gallery(
        &lib.join("Packed"),
        &[("1.jpg", 50), ("2.jpg", 60), ("10.jpg", 70)],
    );
    run(&mut conn);
    let id = id_of(&conn, "Packed");

    // Repack: the folder becomes a stored .cbz with the same files.
    let file = fs::File::create(lib.join("Packed.cbz")).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, size) in [("1.jpg", 50), ("2.jpg", 60), ("10.jpg", 70)] {
        zip.start_file(name, opts).unwrap();
        zip.write_all(&vec![7u8; size]).unwrap();
    }
    zip.finish().unwrap();
    fs::remove_dir_all(lib.join("Packed")).unwrap();

    let r = run(&mut conn);
    assert_eq!((r.added, r.moved, r.missing), (0, 1, 0));
    let g = query::gallery(&conn, id).unwrap().unwrap();
    assert_eq!(
        (g.kind, g.path.as_str(), g.title.as_str(), g.page_count),
        (scan::KIND_ARCHIVE, "Packed.cbz", "Packed", 3)
    );
    let names: Vec<String> = query::pages(&conn, id)
        .unwrap()
        .into_iter()
        .map(|p| p.filename)
        .collect();
    assert_eq!(names, ["1.jpg", "2.jpg", "10.jpg"]);

    let r = run(&mut conn);
    assert_eq!(
        (r.added, r.updated, r.moved, r.missing, r.galleries_seen),
        (0, 0, 0, 0, 1)
    );
}

#[test]
fn a_newer_version_from_the_inbox_sets_the_older_one_aside_for_deletion() {
    let (tmp, mut conn) = setup();
    let (inbox, lib) = (tmp.path().join("inbox"), tmp.path().join("library"));
    make_gallery(
        &inbox.join("Diary"),
        &[("1.jpg", 10), ("2.jpg", 20), ("3.jpg", 30)],
    );
    make_gallery(&lib.join("Diary"), &[("1.jpg", 10), ("2.jpg", 20)]);
    make_gallery(&inbox.join("Other"), &[("1.jpg", 40)]);
    make_gallery(&lib.join("Other"), &[("1.jpg", 41)]);
    run(&mut conn);
    let in_root = |conn: &Connection, name: &str, root: &str| -> i64 {
        conn.query_row("SELECT g.id FROM galleries g JOIN roots r ON r.id=g.root_id WHERE r.name=?2 AND g.path=?1", [name, root], |r| r.get(0)).unwrap()
    };
    let (new, old) = (
        in_root(&conn, "Diary", "inbox"),
        in_root(&conn, "Diary", "library"),
    );
    let (other_new, other_old) = (
        in_root(&conn, "Other", "inbox"),
        in_root(&conn, "Other", "library"),
    );
    let lib_root: i64 = conn
        .query_row("SELECT id FROM roots WHERE name='library'", [], |r| {
            r.get(0)
        })
        .unwrap();
    // The library's Diary is linked to version 100, the inbox's to 300, of the same gallery.
    pandeh_core::chain::record(&conn, old, 100, 100, 300, "", 1).unwrap();
    pandeh_core::chain::record(&conn, new, 300, 100, 300, "", 1).unwrap();
    // Other: both linked, but to different galleries.
    pandeh_core::chain::record(&conn, other_old, 500, 500, 500, "", 1).unwrap();
    pandeh_core::chain::record(&conn, other_new, 600, 600, 600, "", 1).unwrap();

    let m = pandeh_core::inbox::move_out_of_inbox(&conn, new, lib_root).unwrap();
    assert_eq!(m.to, lib.join("Diary"));
    assert_eq!(m.set_aside, Some((old, "Diary".to_string(), true)));
    assert!(lib.join("Diary").join("3.jpg").is_file() && !inbox.join("Diary").exists());
    assert!(lib.join("Diary (older version)").join("2.jpg").is_file());
    let path_of = |conn: &Connection, id: i64| {
        conn.query_row("SELECT path FROM galleries WHERE id=?1", [id], |r| {
            r.get::<_, String>(0)
        })
        .unwrap()
    };
    assert_eq!(
        (path_of(&conn, new).as_str(), path_of(&conn, old).as_str()),
        ("Diary", "Diary (older version)")
    );
    let queued: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM delete_queue WHERE gallery_id=?1)",
            [old],
            |r| r.get(0),
        )
        .unwrap();
    assert!(queued);
    // The next scan agrees: nothing new, moved or missing.
    let r = run(&mut conn);
    assert_eq!((r.added, r.moved, r.missing), (0, 0, 0));

    // A different gallery under the same name is still left alone.
    assert!(pandeh_core::inbox::move_out_of_inbox(&conn, other_new, lib_root).is_err());
    assert!(inbox.join("Other").is_dir() && lib.join("Other").is_dir());

    // Undone as the app records it: the new copy back to the inbox, the old one back to its
    // name and out of the delete queue.
    let in_root_id: i64 = conn
        .query_row("SELECT id FROM roots WHERE name='inbox'", [], |r| r.get(0))
        .unwrap();
    let files = serde_json::json!({ "move": [[new, in_root_id, "Diary"], [old, lib_root, "Diary"]], "unqueue": [old] });
    let h = pandeh_core::history::record_files(
        &conn,
        "Moved to the library: Diary",
        &[new, old],
        serde_json::json!([]),
        files,
    )
    .unwrap();
    pandeh_core::history::undo(&mut conn, h).unwrap();
    assert!(
        inbox.join("Diary").join("3.jpg").is_file()
            && lib.join("Diary").join("2.jpg").is_file()
            && !lib.join("Diary (older version)").exists()
    );
    assert_eq!(
        (path_of(&conn, new).as_str(), path_of(&conn, old).as_str()),
        ("Diary", "Diary")
    );
    let queued: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM delete_queue WHERE gallery_id=?1)",
            [old],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!queued);
}

#[test]
fn finished_inbox_gallery_moves_to_the_library_and_keeps_everything() {
    let (tmp, mut conn) = setup();
    make_gallery(
        &tmp.path().join("inbox").join("New").join("Gamma"),
        &[("1.jpg", 10), ("2.jpg", 20)],
    );
    make_gallery(&tmp.path().join("inbox").join("Delta"), &[("1.jpg", 11)]);
    make_gallery(&tmp.path().join("library").join("Delta"), &[("1.jpg", 12)]);
    run(&mut conn);
    let gamma = conn
        .query_row("SELECT id FROM galleries WHERE path='New/Gamma'", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap();
    let lib_root: i64 = conn
        .query_row("SELECT id FROM roots WHERE name='library'", [], |r| {
            r.get(0)
        })
        .unwrap();
    conn.execute(
        "UPDATE galleries SET finished=1, rating=4 WHERE id=?1",
        [gamma],
    )
    .unwrap();
    assert_eq!(
        pandeh_core::inbox::finished_in_inbox(&conn).unwrap(),
        [gamma]
    );

    let to = pandeh_core::inbox::move_to_library(&conn, gamma, lib_root).unwrap();
    assert_eq!(to, tmp.path().join("library").join("Gamma"));
    assert!(
        to.join("2.jpg").is_file() && !tmp.path().join("inbox").join("New").join("Gamma").exists()
    );
    assert!(pandeh_core::inbox::finished_in_inbox(&conn)
        .unwrap()
        .is_empty());

    // The next scan sees nothing new, missing or moved: same gallery, same rating.
    let r = run(&mut conn);
    assert_eq!((r.added, r.missing), (0, 0));
    let g = query::gallery(&conn, gamma).unwrap().unwrap();
    assert_eq!(
        (g.root_id, g.path.as_str(), g.rating, g.page_count),
        (lib_root, "Gamma", 4.0, 2)
    );

    // A name already taken in the library is left alone, and so is a gallery that is not in the inbox.
    let delta: i64 = conn.query_row("SELECT g.id FROM galleries g JOIN roots r ON r.id=g.root_id WHERE r.name='inbox' AND g.path='Delta'", [], |r| r.get(0)).unwrap();
    assert!(pandeh_core::inbox::move_to_library(&conn, delta, lib_root).is_err());
    assert!(tmp
        .path()
        .join("inbox")
        .join("Delta")
        .join("1.jpg")
        .is_file());
    assert!(pandeh_core::inbox::move_to_library(&conn, gamma, lib_root).is_err());
}

#[test]
fn the_event_in_a_name_becomes_a_tag_that_stays_after_a_rename() {
    let (tmp, mut conn) = setup();
    let lib = tmp.path().join("library");
    make_gallery(
        &lib.join("(C105) [Blue Circle (Akane)] Little Garden [English]"),
        &[("1.jpg", 10), ("2.jpg", 20)],
    );
    make_gallery(&lib.join("(1) Saved twice"), &[("1.jpg", 30)]);
    run(&mut conn);
    let id = id_of(
        &conn,
        "(C105) [Blue Circle (Akane)] Little Garden [English]",
    );
    let events = |conn: &Connection, id: i64| -> Vec<String> {
        pandeh_core::tags::for_gallery(conn, id)
            .unwrap()
            .into_iter()
            .filter(|t| t.namespace == "event")
            .map(|t| t.name)
            .collect()
    };
    assert_eq!(events(&conn, id), ["c105"]);
    assert!(
        events(&conn, id_of(&conn, "(1) Saved twice")).is_empty(),
        "a copy number is no event"
    );
    let search = |conn: &Connection, q: &str| {
        query::list_ids(
            conn,
            &query::ListSpec {
                query: q.into(),
                ..Default::default()
            },
        )
        .unwrap()
    };
    assert_eq!(search(&conn, "event:c105"), [id]);

    // The event taken out of the name: the tag stays, and so does the search.
    fs::rename(
        lib.join("(C105) [Blue Circle (Akane)] Little Garden [English]"),
        lib.join("[Blue Circle (Akane)] Little Garden [English]"),
    )
    .unwrap();
    run(&mut conn);
    assert_eq!(
        id_of(&conn, "[Blue Circle (Akane)] Little Garden [English]"),
        id
    );
    assert_eq!(events(&conn, id), ["c105"]);
    assert_eq!(search(&conn, "event:c105"), [id]);

    // A site match drops the name's guesses, not the event.
    conn.execute(
        "INSERT OR IGNORE INTO tags(namespace, name) VALUES ('female', 'glasses')",
        [],
    )
    .unwrap();
    conn.execute("INSERT INTO gallery_tags(gallery_id, tag_id, source, site) SELECT ?1, id, 0, 'e-hentai' FROM tags WHERE namespace='female' AND name='glasses'", [id]).unwrap();
    pandeh_core::meta::drop_folder_tags_after_match(&conn, Some(id)).unwrap();
    assert_eq!(events(&conn, id), ["c105"]);

    // Galleries from before the tag existed get it once, when the database is opened.
    let id2 = {
        make_gallery(&lib.join("(COMIC1☆24) [Red] Other"), &[("1.jpg", 40)]);
        run(&mut conn);
        id_of(&conn, "(COMIC1☆24) [Red] Other")
    };
    conn.execute("DELETE FROM gallery_tags WHERE tag_id IN (SELECT id FROM tags WHERE namespace='event') AND gallery_id=?1", [id2]).unwrap();
    conn.execute("DELETE FROM settings WHERE key='event_tags_v2'", [])
        .unwrap();
    drop(conn);
    let conn = db::open(&tmp.path().join("index.db")).unwrap();
    assert_eq!(events(&conn, id2), ["comic1☆24"]);
}

#[test]
fn the_event_in_the_site_title_becomes_a_tag_when_the_name_has_none() {
    let (tmp, mut conn) = setup();
    let lib = tmp.path().join("library");
    make_gallery(&lib.join("[Akane] Little Garden"), &[("1.jpg", 10)]);
    make_gallery(&lib.join("Quiet Room"), &[("1.jpg", 20)]);
    make_gallery(&lib.join("Plain"), &[("1.jpg", 30)]);
    run(&mut conn);
    let (a, b, c) = (
        id_of(&conn, "[Akane] Little Garden"),
        id_of(&conn, "Quiet Room"),
        id_of(&conn, "Plain"),
    );
    let events = |conn: &Connection, id: i64| -> Vec<String> {
        pandeh_core::tags::for_gallery(conn, id)
            .unwrap()
            .into_iter()
            .filter(|t| t.namespace == "event")
            .map(|t| t.name)
            .collect()
    };
    // As a match saves the site's titles: the English one, else the Japanese one.
    assert!(pandeh_core::meta::add_site_event(
        &conn,
        a,
        "(C104) [Blue Circle (Akane)] Little Garden [English]",
        ""
    )
    .unwrap());
    assert!(pandeh_core::meta::add_site_event(
        &conn,
        b,
        "Quiet Room",
        "(コミティア150) [あかね] 静かな部屋"
    )
    .unwrap());
    assert!(!pandeh_core::meta::add_site_event(&conn, c, "Plain", "").unwrap());
    assert_eq!(
        (events(&conn, a), events(&conn, b), events(&conn, c)),
        (
            vec!["c104".to_string()],
            vec!["コミティア150".to_string()],
            vec![]
        )
    );

    // Galleries linked before: the one-time pass reads their saved site titles.
    conn.execute(
        "DELETE FROM gallery_tags WHERE tag_id IN (SELECT id FROM tags WHERE namespace='event')",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE galleries SET site_title='(C104) [Blue Circle (Akane)] Little Garden' WHERE id=?1",
        [a],
    )
    .unwrap();
    conn.execute("DELETE FROM settings WHERE key='event_tags_v2'", [])
        .unwrap();
    drop(conn);
    let conn = db::open(&tmp.path().join("index.db")).unwrap();
    assert_eq!(events(&conn, a), ["c104"]);
}

/// Set a folder's "date modified".
fn set_dir_time(dir: &Path, t: std::time::SystemTime) {
    #[cfg(windows)]
    let f = {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_WRITE_ATTRIBUTES; FILE_FLAG_BACKUP_SEMANTICS (needed to open a folder)
        fs::OpenOptions::new()
            .access_mode(0x100)
            .custom_flags(0x0200_0000)
            .open(dir)
            .unwrap()
    };
    #[cfg(not(windows))]
    let f = fs::File::open(dir).unwrap();
    f.set_modified(t).unwrap();
}

#[test]
fn a_folder_date_set_back_brings_date_added_back_but_new_pages_do_not_move_it() {
    let (tmp, mut conn) = setup();
    let lib = tmp.path().join("library");
    make_gallery(&lib.join("Moved"), &[("1.jpg", 5)]);
    run(&mut conn);
    let id = id_of(&conn, "Moved");
    let added = |conn: &Connection| {
        conn.query_row("SELECT added_at FROM galleries WHERE id=?1", [id], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
    };
    let first = added(&conn);

    // The folder's date is set back a year (fixing a move that stamped it with the move's date).
    let year_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(365 * 86_400);
    set_dir_time(&lib.join("Moved"), year_ago);
    let r = run(&mut conn);
    assert_eq!(r.updated, 1);
    let want = year_ago
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    assert!(
        (added(&conn) - want).abs() < 1000,
        "{} vs {want}",
        added(&conn)
    );
    assert!(added(&conn) < first);

    // A page added later raises the folder's date again; "date added" stays.
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(lib.join("Moved").join("2.jpg"), [0u8; 3]).unwrap();
    let r = run(&mut conn);
    assert_eq!(r.updated, 1);
    assert!((added(&conn) - want).abs() < 1000);
}

#[test]
fn a_folder_inside_another_is_told_by_the_paths() {
    let inside = pandeh_core::scan::is_inside;
    assert!(inside("/books/library", "/books/library"));
    assert!(inside("/books/library/", "/books/library/unread/new"));
    assert!(!inside("/books/library", "/books/library 2"));
    assert!(!inside("/books/library", "/books"));
    #[cfg(windows)]
    {
        assert!(inside(r"P:\Library", r"p:\library\Unread\"));
        assert!(inside(r"P:\", "P:/Unread"));
        assert!(inside(r"\\server\share", r"\\SERVER\share\Unread"));
        assert!(!inside(r"P:\Library", r"C:\Library"));
    }
}

#[test]
fn an_unfinished_download_is_not_a_gallery() {
    let (tmp, mut conn) = setup();
    let inbox = tmp.path().join("inbox");
    let work = inbox.join("New One.7.images");
    make_gallery(&work, &[("001.jpg", 10), ("002.jpg", 20)]);
    // Named alike, but no download of ours.
    make_gallery(&inbox.join("Holiday.8.images"), &[("001.jpg", 30)]);
    conn.execute(
        "INSERT INTO downloads(id, url, name, state, added_at) VALUES (7, 'x', 'New One', 'active', 0)",
        [],
    )
    .unwrap();
    assert_eq!(run(&mut conn).added, 1);
    // More pages arrive: nothing to update.
    fs::write(work.join("003.jpg"), [1u8; 5]).unwrap();
    let r = run(&mut conn);
    assert_eq!((r.added, r.updated, r.missing), (0, 0, 0));
    // One left behind by a finished download is shown, rather than hidden for good.
    conn.execute("UPDATE downloads SET state='done'", [])
        .unwrap();
    assert_eq!(run(&mut conn).added, 1);
}

#[test]
fn only_a_finished_download_starts_a_scan() {
    let base = Path::new("base").join(".hidden");
    let (outer, inner) = (base.join("lib"), base.join("lib").join(".more"));
    let own = |p: &Path| scan::only_temporary(&[outer.clone(), inner.clone()], p);
    let work = outer.join("Unread").join("New.7.images");
    assert!(own(&work));
    assert!(own(&work.join("001.jpg")));
    assert!(own(&work.join("001.jpg.part")));
    assert!(own(&outer.join("New.7.part")));
    assert!(own(&outer.join(".pandeh-trash").join("Old")));
    assert!(!own(&outer.join("New.zip")));
    assert!(!own(&outer.join("Gallery").join("001.jpg")));
    assert!(!own(&outer.join("Holiday.images").join("1.jpg")));
    // A library folder of its own, and somewhere that isn't in one.
    assert!(!own(&inner.join("Gallery")));
    assert!(!own(&base.join("elsewhere")));
}

/// The scan of a few files alone.
fn run_files(conn: &Connection, files: &[std::path::PathBuf]) -> Option<scan::ScanReport> {
    scan::scan_files(conn, files, &Arc::new(scan::ScanProgress::default())).unwrap()
}

fn zip_gallery(file: &Path, pages: &[(&str, usize)]) {
    let mut z = zip::ZipWriter::new(fs::File::create(file).unwrap());
    let o = zip::write::SimpleFileOptions::default();
    for (name, size) in pages {
        z.start_file(*name, o).unwrap();
        z.write_all(&vec![7u8; *size]).unwrap();
    }
    z.finish().unwrap();
}

#[test]
fn a_finished_download_is_taken_in_without_looking_at_the_rest() {
    let (tmp, mut conn) = setup();
    let inbox = tmp.path().join("inbox");
    make_gallery(&inbox.join("Old One"), &[("001.jpg", 10)]);
    assert_eq!(run(&mut conn).added, 1);
    // Two arrive, an archive and a folder. Something else changed too, which is not its business.
    let (archive, folder) = (inbox.join("Paper Boats.zip"), inbox.join("Paper Lanterns"));
    zip_gallery(&archive, &[("001.jpg", 11), ("002.jpg", 12)]);
    make_gallery(&folder, &[("001.jpg", 21), ("002.jpg", 22)]);
    make_gallery(&inbox.join("By Hand"), &[("001.jpg", 31)]);
    fs::remove_dir_all(inbox.join("Old One")).unwrap();
    let r = run_files(&conn, &[archive.clone(), folder.clone()]).unwrap();
    let ids = [
        id_of(&conn, "Paper Boats.zip"),
        id_of(&conn, "Paper Lanterns"),
    ];
    assert!(r.files_only);
    assert_eq!((r.added, r.updated, r.missing), (2, 0, 0));
    assert_eq!(r.new, ids);
    // Looked at again: nothing new.
    let r = run_files(&conn, std::slice::from_ref(&archive)).unwrap();
    assert_eq!((r.added, r.updated, r.moved), (0, 0, 0));
    // The whole scan finds what the other left alone, and has nothing to say to these two.
    let r = run(&mut conn);
    assert_eq!((r.added, r.updated, r.moved, r.missing), (1, 0, 0, 1));
    assert_eq!(
        [
            id_of(&conn, "Paper Boats.zip"),
            id_of(&conn, "Paper Lanterns")
        ],
        ids
    );
    // Saved over the one there: the same gallery with other pages.
    zip_gallery(
        &archive,
        &[("001.jpg", 11), ("002.jpg", 12), ("003.jpg", 13)],
    );
    let r = run_files(&conn, &[archive]).unwrap();
    assert_eq!((r.added, r.updated), (0, 1));
    assert_eq!(r.changed, ids[..1]);
}

#[test]
fn what_one_file_cannot_tell_is_left_to_a_whole_scan() {
    let (tmp, mut conn) = setup();
    let inbox = tmp.path().join("inbox");
    make_gallery(
        &inbox.join("Paper Boats"),
        &[("001.jpg", 10), ("002.jpg", 11)],
    );
    run(&mut conn);
    let id = id_of(&conn, "Paper Boats");
    // The same contents under another name: moved there, or a copy? Only a look at both says.
    fs::rename(inbox.join("Paper Boats"), inbox.join("Paper Boats 2")).unwrap();
    assert!(run_files(&conn, &[inbox.join("Paper Boats 2")]).is_none());
    assert_eq!(run(&mut conn).moved, 1);
    assert_eq!(id_of(&conn, "Paper Boats 2"), id);
    // Outside the library, gone again, not a gallery, holding other galleries, and hidden.
    let outside = tmp.path().join("elsewhere");
    make_gallery(&outside, &[("001.jpg", 40)]);
    fs::write(inbox.join("cut short.zip"), b"PK").unwrap();
    make_gallery(&inbox.join("Series"), &[("001.jpg", 50)]);
    make_gallery(&inbox.join("Series").join("Part 1"), &[("001.jpg", 51)]);
    make_gallery(&inbox.join(".hidden"), &[("001.jpg", 60)]);
    for file in [
        outside,
        inbox.join("gone.zip"),
        inbox.join("cut short.zip"),
        inbox.join("Series"),
        inbox.join(".hidden"),
    ] {
        assert!(
            run_files(&conn, std::slice::from_ref(&file)).is_none(),
            "{file:?}"
        );
    }
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM galleries", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn a_file_in_an_inbox_inside_the_main_folder_belongs_to_the_inbox() {
    let tmp = tempfile::tempdir().unwrap();
    let main = tmp.path().join("Main");
    let inbox = main.join("Unread");
    fs::create_dir_all(&inbox).unwrap();
    let mut conn = db::open(&tmp.path().join("index.db")).unwrap();
    for (name, dir, role) in [
        ("main", &main, db::RootRole::Library),
        ("unread", &inbox, db::RootRole::Inbox),
    ] {
        db::add_root(&conn, name, dir.to_str().unwrap(), role).unwrap();
    }
    zip_gallery(&inbox.join("Paper Boats.zip"), &[("001.jpg", 10)]);
    // The folder in another case, as a setting may have it, on Windows: as on disk all the same.
    let named = if cfg!(windows) {
        main.join("UNREAD").join("paper boats.ZIP")
    } else {
        inbox.join("Paper Boats.zip")
    };
    assert_eq!(run_files(&conn, &[named]).unwrap().added, 1);
    let at: (String, String) = conn
        .query_row(
            "SELECT g.path, r.role FROM galleries g JOIN roots r ON r.id=g.root_id",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(at, ("Paper Boats.zip".into(), "inbox".into()));
    let r = run(&mut conn);
    assert_eq!((r.added, r.updated, r.moved, r.missing), (0, 0, 0, 0));
}
