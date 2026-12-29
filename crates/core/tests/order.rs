//! Tools → Problems → Check page order: galleries downloaded image by image whose file names
//! don't sort in page order.

use pandeh_core::rusqlite::{params, Connection};
use pandeh_core::{db, history, internal, order, query, scan};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// An archive of these files, in this order, each holding its own name. From long ago.
fn archive(path: &Path, names: &[&str]) {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for n in names {
        zip.start_file(*n, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(format!("picture {n}").as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    pandeh_core::platform::set_modified(path, old_date()).unwrap();
}

fn old_date() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000)
}

/// What each page holds, as the library shows them.
fn shown(conn: &Connection, id: i64, archive: &Path) -> Vec<String> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(archive).unwrap()).unwrap();
    let pages = query::pages(conn, id).unwrap();
    pages
        .iter()
        .map(|p| {
            let mut s = String::new();
            zip.by_name(&p.filename)
                .unwrap()
                .read_to_string(&mut s)
                .unwrap();
            s.trim_start_matches("picture ").to_string()
        })
        .collect()
}

#[test]
fn page_order_is_found_fixed_and_taken_back() {
    let tmp = tempfile::tempdir().unwrap();
    let lib = tmp.path().join("library");
    std::fs::create_dir_all(&lib).unwrap();
    let mut conn = db::open(&tmp.path().join("index.db")).unwrap();
    let root = db::add_root(&conn, "l", lib.to_str().unwrap(), db::RootRole::Library).unwrap();
    let roots = HashMap::from([(root, PathBuf::from(&lib))]);
    let right = ["cover.jpg", "b.jpg", "a.jpg"];
    archive(&lib.join("Mixed.zip"), &right);
    archive(&lib.join("Fine.zip"), &["1.jpg", "2.jpg"]);
    // Out of order too, but not PandEH's own work: someone may want it so.
    archive(&lib.join("Other.zip"), &right);
    // Something else in it: left alone.
    archive(&lib.join("Notes.zip"), &["b.jpg", "a.jpg", "info.txt"]);
    scan::scan_all(&mut conn, &Default::default(), &Default::default()).unwrap();
    let id = |name: &str| -> i64 {
        conn.query_row(
            "SELECT id FROM galleries WHERE path=?1",
            [format!("{name}.zip")],
            |r| r.get(0),
        )
        .unwrap()
    };
    let (mixed, file) = (id("Mixed"), lib.join("Mixed.zip"));
    for name in ["Mixed", "Fine", "Notes"] {
        internal::set(&conn, id(name), internal::IMAGE_DOWNLOAD, true).unwrap();
    }
    assert_eq!(shown(&conn, mixed, &file), ["a.jpg", "b.jpg", "cover.jpg"]);
    // Read since: stopped at b.jpg, with cover.jpg picked as the cover.
    conn.execute(
        "UPDATE galleries SET last_page=1, cover_page=2, last_read_at=?2, rating=4 WHERE id=?1",
        params![mixed, pandeh_core::now_ms()],
    )
    .unwrap();

    let found = |c: &Connection| order::out_of_order(c, &roots, &|_, _| true).unwrap();
    assert_eq!(found(&conn), (vec![mixed], 0));
    assert_eq!(
        order::out_of_order(&conn, &roots, &|_, _| false).unwrap(),
        (vec![], 0)
    );
    let ids = [mixed, id("Fine")];
    let files = serde_json::json!({ "page_names": ids });
    let entry = history::begin_files(&conn, "Page order", &ids, files.clone()).unwrap();
    assert!(order::number_pages(&conn, mixed, &lib).unwrap());
    assert!(!order::number_pages(&conn, mixed, &lib).unwrap());
    assert!(!order::number_pages(&conn, ids[1], &lib).unwrap());
    entry.finish(&conn, "Page order", &ids, files).unwrap();

    assert_eq!(shown(&conn, mixed, &file), right);
    let names = |c: &Connection| -> Vec<String> {
        let pages = query::pages(c, mixed).unwrap();
        pages.into_iter().map(|p| p.filename).collect()
    };
    assert_eq!(names(&conn), ["1_cover.jpg", "2_b.jpg", "3_a.jpg"]);
    // The same place and cover, the archive's own date, and nothing left beside it.
    let at = |c: &Connection| -> (i64, i64, f64) {
        c.query_row(
            "SELECT last_page, cover_page, rating FROM galleries WHERE id=?1",
            [mixed],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    };
    assert_eq!(at(&conn), (1, 0, 4.0));
    let date = std::fs::metadata(&file).unwrap().modified().unwrap();
    assert_eq!(date, old_date());
    assert_eq!(std::fs::read_dir(&lib).unwrap().count(), 4);
    assert_eq!(found(&conn), (vec![], 0));
    // A scan finds nothing changed.
    let r = scan::scan_all(&mut conn, &Default::default(), &Default::default()).unwrap();
    assert_eq!((r.added, r.updated, r.missing), (0, 0, 0));

    // Taken back: named as before. The one that was never changed stays as it is.
    let entry = history::list(&conn, 1).unwrap()[0].id;
    history::undo(&mut conn, entry).unwrap();
    assert_eq!(names(&conn), ["a.jpg", "b.jpg", "cover.jpg"]);
    assert_eq!(at(&conn), (1, 2, 4.0));
}

#[test]
fn a_place_from_the_older_copy_or_at_the_end_is_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let mut conn = db::open(&tmp.path().join("index.db")).unwrap();
    let dir = tmp.path().to_str().unwrap();
    db::add_root(&conn, "l", dir, db::RootRole::Library).unwrap();
    archive(&tmp.path().join("G.zip"), &["z.jpg", "x.jpg", "y.jpg"]);
    scan::scan_all(&mut conn, &Default::default(), &Default::default()).unwrap();
    // Read before this copy was made.
    conn.execute("UPDATE galleries SET last_page=1, last_read_at=1000", [])
        .unwrap();
    let id = conn
        .query_row("SELECT id FROM galleries", [], |r| r.get(0))
        .unwrap();
    assert!(order::number_pages(&conn, id, tmp.path()).unwrap());
    let last = |c: &Connection| query::gallery(c, id).unwrap().unwrap().last_page;
    assert_eq!(last(&conn), 1);
    // Read to the end in the wrong order: still read to the end.
    conn.execute(
        "UPDATE galleries SET last_page=2, last_read_at=?1",
        [pandeh_core::now_ms()],
    )
    .unwrap();
    assert!(order::unnumber_pages(&conn, id, tmp.path()).unwrap());
    assert_eq!(last(&conn), 2);
}
