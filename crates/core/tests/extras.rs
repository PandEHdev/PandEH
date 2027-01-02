//! Phase 7 tools against real temporary directories: pack/unpack, delete,
//! export/import, problem fixes, duplicates, statistics, the page cache.

use pandeh_core::rusqlite::Connection;
use pandeh_core::{
    collections, db, dupes, export, history, internal, pack, pagecache, platform, problems, query,
    scan, stats, styles, tags, trash, versions,
};
use std::fs;
use std::path::Path;
use std::sync::Arc;

fn jpeg(seed: u32, w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        image::Rgb([
            ((x + seed * 37) % 256) as u8,
            ((y * 2 + seed * 11) % 256) as u8,
            (seed * 50 % 256) as u8,
        ])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
    out.into_inner()
}

fn make_gallery(dir: &Path, pages: usize, seed: u32) {
    fs::create_dir_all(dir).unwrap();
    for i in 0..pages {
        fs::write(
            dir.join(format!("{:03}.jpg", i + 1)),
            jpeg(seed + i as u32, 60 + i as u32, 80),
        )
        .unwrap();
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

fn setup() -> (tempfile::TempDir, Connection, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let lib = tmp.path().join("library");
    fs::create_dir_all(&lib).unwrap();
    let conn = db::open(&tmp.path().join("index.db")).unwrap();
    db::add_root(
        &conn,
        "library",
        lib.to_str().unwrap(),
        db::RootRole::Library,
    )
    .unwrap();
    (tmp, conn, lib)
}

fn id_of(conn: &Connection, folder: &str) -> i64 {
    conn.query_row(
        "SELECT id FROM galleries WHERE folder_name=?1",
        [folder],
        |r| r.get(0),
    )
    .unwrap()
}

/// A page held open (the reader, a thumbnail worker) keeps Windows from moving the
/// original aside. Neither direction may then leave two copies behind.
#[cfg(windows)]
#[test]
fn packing_as_zip_makes_a_zip_that_scans_as_the_same_gallery() {
    let (_tmp, mut conn, lib) = setup();
    make_gallery(&lib.join("Zipped"), 3, 7);
    run(&mut conn);
    let id = id_of(&conn, "Zipped");
    let rel = pack::pack_as(&lib, "Zipped", "zip").unwrap();
    assert_eq!(rel, "Zipped.zip");
    assert!(lib.join("Zipped.zip").is_file() && !lib.join("Zipped").exists());
    let r = run(&mut conn);
    assert_eq!((r.added, r.missing), (0, 0));
    let g = query::gallery(&conn, id).unwrap().unwrap();
    assert_eq!(
        (g.kind, g.path.as_str()),
        (scan::KIND_ARCHIVE, "Zipped.zip")
    );
}

// Windows only: other systems have no share mode, so nothing can hold a file "in use".
#[cfg(windows)]
#[test]
fn pack_and_unpack_leave_one_copy_when_the_original_is_in_use() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_tmp, mut conn, lib) = setup();
    make_gallery(&lib.join("Busy"), 3, 1);
    run(&mut conn);
    let id = id_of(&conn, "Busy");
    let open_exclusively = |p: &Path| {
        fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(p)
            .unwrap()
    };

    let held = open_exclusively(&lib.join("Busy").join("001.jpg"));
    let err = pack::pack(&lib, "Busy").unwrap_err();
    assert!(format!("{err:#}").contains("in use"), "{err:#}");
    assert!(lib.join("Busy").join("003.jpg").is_file());
    assert!(!lib.join("Busy.cbz").exists() && !lib.join("Busy.cbz.tmp").exists());
    assert!(pack::holding(&lib).is_empty());
    drop(held);
    let r = run(&mut conn);
    assert_eq!((r.added, r.missing), (0, 0));

    // Packed for real, then the archive is the one held open.
    let rel = pack::pack(&lib, "Busy").unwrap();
    run(&mut conn);
    let held = open_exclusively(&lib.join(&rel));
    let err = pack::unpack(&lib, &rel).unwrap_err();
    assert!(format!("{err:#}").contains("in use"), "{err:#}");
    assert!(lib.join(&rel).is_file());
    assert!(!lib.join("Busy").exists() && !lib.join("Busy.unpacking").exists());
    drop(held);
    let r = run(&mut conn);
    assert_eq!((r.added, r.missing), (0, 0));
    assert_eq!(
        query::gallery(&conn, id).unwrap().unwrap().kind,
        scan::KIND_ARCHIVE
    );
}

/// Emptying the holding area deletes an original only if its copy is still there
/// and still holds every one of its files, byte for byte, as when it was checked.
#[test]
fn holding_area_deletes_only_originals_whose_copy_still_matches() {
    let (_tmp, _conn, lib) = setup();
    for (i, name) in ["Fine", "Gone", "Damaged", "Changed", "Unrecorded"]
        .iter()
        .enumerate()
    {
        make_gallery(&lib.join(name), 3, i as u32 * 10);
        pack::pack(&lib, name).unwrap();
    }
    let held = |name: &str| lib.join(pack::HOLDING_DIR).join(name);
    // Gone: the archive was deleted.
    fs::remove_file(lib.join("Gone.cbz")).unwrap();
    // Damaged: same file names, but one page is not what the original held.
    {
        let mut zip = zip::ZipWriter::new(fs::File::create(lib.join("Damaged.cbz")).unwrap());
        for page in ["001.jpg", "002.jpg", "003.jpg"] {
            zip.start_file(page, zip::write::SimpleFileOptions::default())
                .unwrap();
            let bytes = if page == "002.jpg" {
                b"not the page".to_vec()
            } else {
                fs::read(held("Damaged").join(page)).unwrap()
            };
            std::io::Write::write_all(&mut zip, &bytes).unwrap();
        }
        zip.finish().unwrap();
    }
    // Unrecorded: nothing says what replaced it.
    fs::remove_file(lib.join(pack::HOLDING_DIR).join("Unrecorded.copied-to")).unwrap();

    let checks = pack::check_holding(&lib);
    assert_eq!(checks.len(), 5, "notes are not listed as originals");
    let verdict = |name: &str| {
        checks
            .iter()
            .find(|c| c.held == held(name))
            .map(|c| c.verdict.clone())
            .unwrap()
    };
    assert!(matches!(verdict("Fine"), pack::Verdict::Ready(_)));
    assert!(matches!(verdict("Changed"), pack::Verdict::Ready(_)));
    assert!(
        matches!(verdict("Gone"), pack::Verdict::Kept(why) if why.contains("is gone")),
        "{:?}",
        verdict("Gone")
    );
    assert!(
        matches!(verdict("Damaged"), pack::Verdict::Kept(why) if why.contains("002.jpg differs")),
        "{:?}",
        verdict("Damaged")
    );
    assert!(
        matches!(verdict("Unrecorded"), pack::Verdict::Kept(why) if why.contains("no record")),
        "{:?}",
        verdict("Unrecorded")
    );

    // Changed: the archive is rewritten between the check and the delete.
    let mut bytes = fs::read(lib.join("Changed.cbz")).unwrap();
    bytes.extend_from_slice(b"trailing");
    fs::write(lib.join("Changed.cbz"), bytes).unwrap();

    let r = pack::empty_checked(&checks);
    assert_eq!(r.deleted, 1);
    assert_eq!(r.kept.len(), 4, "{:?}", r.kept);
    assert!(r
        .kept
        .iter()
        .any(|(n, why)| n == "Changed" && why.contains("changed after it was checked")));
    assert!(!held("Fine").exists() && !lib.join(pack::HOLDING_DIR).join("Fine.copied-to").exists());
    for name in ["Gone", "Damaged", "Changed", "Unrecorded"] {
        assert!(held(name).join("003.jpg").is_file(), "{name} must be kept");
    }
}

#[test]
fn pack_and_unpack_keep_identity_and_hold_the_original() {
    let (_tmp, mut conn, lib) = setup();
    make_gallery(&lib.join("[akane] Packed"), 4, 1);
    run(&mut conn);
    let id = id_of(&conn, "[akane] Packed");
    tags::add(&conn, id, "", "keep me", tags::SOURCE_USER).unwrap();
    let original = fs::read(lib.join("[akane] Packed").join("002.jpg")).unwrap();

    let rel = pack::pack(&lib, "[akane] Packed").unwrap();
    assert_eq!(rel, "[akane] Packed.cbz");
    assert!(lib.join(&rel).is_file() && !lib.join("[akane] Packed").exists());
    assert_eq!(pack::holding(&lib).len(), 1);
    let r = run(&mut conn);
    assert_eq!((r.added, r.moved, r.missing), (0, 1, 0));
    let g = query::gallery(&conn, id).unwrap().unwrap();
    assert_eq!(
        (g.kind, g.page_count, g.title.as_str()),
        (scan::KIND_ARCHIVE, 4, "Packed")
    );
    assert_eq!(
        tags::for_gallery(&conn, id)
            .unwrap()
            .iter()
            .filter(|t| t.name == "keep me")
            .count(),
        1
    );
    // The archive serves the same bytes.
    let src = pandeh_core::io::PageSource::new(&lib, &g.path, g.kind, "002.jpg");
    assert_eq!(pandeh_core::io::read_page(&src).unwrap(), original);

    // And back again.
    let rel = pack::unpack(&lib, &g.path).unwrap();
    assert_eq!(rel, "[akane] Packed");
    assert_eq!(fs::read(lib.join(&rel).join("002.jpg")).unwrap(), original);
    let r = run(&mut conn);
    assert_eq!((r.added, r.moved, r.missing), (0, 1, 0));
    assert_eq!(
        query::gallery(&conn, id).unwrap().unwrap().kind,
        scan::KIND_FOLDER
    );
    assert_eq!(pack::holding(&lib).len(), 2);
    // The held archive was replaced by the folder now in the library: ready. The held
    // folder was replaced by that archive, which is in the holding area itself now: kept.
    let checks = pack::check_holding(&lib);
    let ready: Vec<String> = checks
        .iter()
        .filter(|c| matches!(c.verdict, pack::Verdict::Ready(_)))
        .map(|c| c.held.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(ready, ["[akane] Packed.cbz"]);
    let r = pack::empty_checked(&checks);
    assert_eq!((r.deleted, r.kept.len()), (1, 1));
    assert_eq!(pack::holding(&lib).len(), 1);
    assert!(lib.join("[akane] Packed").join("002.jpg").is_file());

    // A folder with sub-folders is refused and left alone.
    fs::create_dir_all(lib.join("[akane] Packed").join("sub")).unwrap();
    assert!(pack::pack(&lib, "[akane] Packed").is_err());
    assert!(lib.join("[akane] Packed").join("001.jpg").exists());
}

#[test]
fn delete_queue_permanent_and_trash_folder() {
    let (_tmp, mut conn, lib) = setup();
    for name in ["A", "B", "C"] {
        make_gallery(
            &lib.join(name),
            2,
            name.len() as u32 + name.as_bytes()[0] as u32,
        );
    }
    run(&mut conn);
    let (a, b) = (id_of(&conn, "A"), id_of(&conn, "B"));
    trash::queue(&conn, a).unwrap();
    trash::queue_because(&conn, b, trash::reason::DUPLICATE).unwrap();
    // Queued again for another reason: the first one stays.
    trash::queue(&conn, b).unwrap();
    let q = trash::queued(&conn).unwrap();
    assert_eq!(q.len(), 2);
    // By gallery: queued in the same millisecond, either may be listed first.
    let reason = |id: i64| &q.iter().find(|q| q.gallery_id == id).unwrap().reason;
    assert_eq!(reason(a), trash::reason::BY_YOU);
    assert_eq!(reason(b), trash::reason::DUPLICATE);
    assert!(q.iter().all(|q| q.added_at > 0));
    trash::unqueue(&conn, b).unwrap();
    assert_eq!(
        trash::queued(&conn)
            .unwrap()
            .iter()
            .map(|q| q.gallery_id)
            .collect::<Vec<_>>(),
        [a]
    );

    trash::delete_gallery(&conn, a, &lib, trash::DeleteMode::Permanent).unwrap();
    assert!(!lib.join("A").exists() && query::gallery(&conn, a).unwrap().is_none());
    assert!(trash::queued(&conn).unwrap().is_empty());

    trash::delete_gallery(&conn, b, &lib, trash::DeleteMode::TrashFolder).unwrap();
    assert!(!lib.join("B").exists());
    let held: Vec<_> = fs::read_dir(lib.join(trash::TRASH_DIR))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(held.len(), 1);
    assert!(held[0].path().join("001.jpg").exists());
    // Fresh trash is kept; an entry stamped long ago is purged.
    assert_eq!(trash::purge_trash(&lib), 0);
    fs::rename(held[0].path(), lib.join(trash::TRASH_DIR).join("1000-B")).unwrap();
    assert_eq!(trash::purge_trash(&lib), 1);

    // The trash and holding folders are never scanned as galleries.
    let r = run(&mut conn);
    assert_eq!((r.added, r.galleries_seen), (0, 1));
    assert_eq!(query::count_galleries(&conn).unwrap(), 1);
}

#[test]
fn setting_up_a_new_computer_from_an_export() {
    let (tmp, mut conn, lib) = setup();
    make_gallery(&lib.join("One"), 3, 1);
    make_gallery(&lib.join("Two"), 2, 9);
    run(&mut conn);
    let (one, two) = (id_of(&conn, "One"), id_of(&conn, "Two"));
    tags::set_rating(&conn, one, 5.0).unwrap();
    tags::set_rating(&conn, two, 3.0).unwrap();
    let queue = collections::create(&conn, "Queue").unwrap();
    collections::add(&conn, queue, &[two, one]).unwrap();
    db::add_root(&conn, "gone", r"Q:\not\here", db::RootRole::Inbox).unwrap();
    db::set_setting(&conn, "rtl", "1").unwrap();
    db::set_setting(&conn, "lookup_cap:pandachaika", "50").unwrap();
    db::set_setting(&conn, "companion_key", "secret-secret-secret").unwrap();
    db::set_setting(&conn, "main_window", "1,2,3,4").unwrap();
    db::set_setting(&conn, "newer_day_limit", "7000").unwrap();
    db::set_setting(&conn, "newer_download", "1").unwrap();
    db::set_setting(&conn, "newer_gp", "[[1,2]]").unwrap();
    // Tag highlights: one tagset in use, one turned off.
    let set = styles::create_tagset(&conn, "Default").unwrap();
    styles::set_style(&conn, set, "artist:akane", "#745EFF", 25, false).unwrap();
    styles::set_style(&conn, set, "english", "", 5, true).unwrap();
    styles::set_style(&conn, set, "category:manga", "#010203", 100, false).unwrap();
    let all = styles::styles(&conn, set).unwrap();
    let id = |label: &str| all.iter().find(|s| s.label() == label).unwrap().tag_id;
    styles::delete_style(&conn, set, id("category:cosplay")).unwrap();
    let akane = id("artist:akane");
    styles::set_watched(&conn, set, akane, true).unwrap();
    let off = styles::create_tagset(&conn, "Later").unwrap();
    styles::update_tagset(&conn, off, "Later", false, "#112233").unwrap();
    let highlights = |c: &Connection| -> Vec<_> {
        let sets = styles::tagsets(c).unwrap().into_iter();
        sets.map(|s| {
            let tags = styles::styles(c, s.id).unwrap().into_iter();
            let tags: Vec<_> = tags
                .map(|t| (t.label(), t.color, t.weight, t.hidden, t.watched))
                .collect();
            (s.name, s.enabled, s.color, tags)
        })
        .collect()
    };
    let file = tmp.path().join("export.json");
    export::export_library_to(&conn, &file).unwrap();
    // A selection carries none of these.
    let part = export::export_library_for(&conn, Some(&[one])).unwrap();
    for k in ["settings", "folders", "tag_highlights"] {
        assert!(part.get(k).is_none(), "{k}");
    }

    // The new computer: nothing set up, nothing scanned. The library is where it was.
    let mut conn2 = db::open(&tmp.path().join("second.db")).unwrap();
    let r = export::import_setup_from(&mut conn2, &file).unwrap();
    assert_eq!(
        (
            r.folders_added,
            r.folders_missing.as_slice(),
            r.galleries.matched,
            r.galleries.unmatched
        ),
        (1, [r"Q:\not\here".to_string()].as_slice(), 0, 2)
    );
    assert_eq!(db::get_setting(&conn2, "rtl").as_deref(), Some("1"));
    assert_eq!(
        db::get_setting(&conn2, "lookup_cap:pandachaika").as_deref(),
        Some("50")
    );
    assert_eq!(db::get_setting(&conn2, "companion_key"), None);
    assert_eq!(db::get_setting(&conn2, "main_window"), None);
    // The limits, but not whether it is on, nor what was spent.
    assert_eq!(
        db::get_setting(&conn2, "newer_day_limit").as_deref(),
        Some("7000")
    );
    assert_eq!(db::get_setting(&conn2, "newer_download"), None);
    assert_eq!(db::get_setting(&conn2, "newer_gp"), None);
    assert_eq!(highlights(&conn2), highlights(&conn));
    let tags = &highlights(&conn2)[0].3;
    assert!(tags.contains(&("artist:akane".into(), "#745EFF".into(), 25, false, true)));
    assert!(tags.contains(&("english".into(), "".into(), 5, true, false)));
    assert!(tags.contains(&("category:manga".into(), "#010203".into(), 100, false, false)));
    assert!(!tags.iter().any(|t| t.0 == "category:cosplay"));
    assert_eq!(export::waiting_count(&conn2), 2);

    // Only one of them found by the first scan (the other was moved away meanwhile).
    fs::rename(lib.join("Two"), tmp.path().join("Two")).unwrap();
    run(&mut conn2);
    assert_eq!(export::apply_waiting(&mut conn2).unwrap(), 1);
    assert_eq!(export::waiting_count(&conn2), 1);
    assert_eq!(
        query::gallery(&conn2, id_of(&conn2, "One"))
            .unwrap()
            .unwrap()
            .rating,
        5.0
    );
    // It comes back: the rest is brought in, its place in the collection too, and nothing waits.
    fs::rename(tmp.path().join("Two"), lib.join("Two")).unwrap();
    run(&mut conn2);
    assert_eq!(export::apply_waiting(&mut conn2).unwrap(), 1);
    assert_eq!(export::waiting_count(&conn2), 0);
    let two2 = id_of(&conn2, "Two");
    assert_eq!(query::gallery(&conn2, two2).unwrap().unwrap().rating, 3.0);
    let col = collections::list(&conn2).unwrap()[0].id;
    let spec = query::ListSpec {
        collection: Some(col),
        sort: query::SortKey::Collection,
        desc: false,
        ..Default::default()
    };
    assert_eq!(query::list_ids(&conn2, &spec).unwrap().len(), 2);
    assert_eq!(export::apply_waiting(&mut conn2).unwrap(), 0);

    // Importing it again adds no folder twice, and leaves the highlights changed here alone.
    let set2 = styles::create_tagset(&conn2, "Default").unwrap();
    styles::set_style(&conn2, set2, "artist:akane", "#000000", 1, false).unwrap();
    styles::update_tagset(&conn2, set2, "Default", false, "").unwrap();
    let changed = highlights(&conn2);
    let again = export::import_setup_from(&mut conn2, &file).unwrap();
    assert_eq!((again.folders_added, again.galleries.matched), (0, 2));
    assert_eq!(db::list_roots(&conn2).unwrap().len(), 1);
    assert_eq!(highlights(&conn2), changed);
}

#[test]
fn library_export_import_and_backup_rotation() {
    let (tmp, mut conn, lib) = setup();
    make_gallery(&lib.join("[akane] One"), 3, 1);
    make_gallery(&lib.join("Two"), 2, 9);
    run(&mut conn);
    let (one, two) = (id_of(&conn, "[akane] One"), id_of(&conn, "Two"));
    tags::add(&conn, one, "female", "big hat", tags::SOURCE_USER).unwrap();
    tags::set_favorite(&conn, one, true).unwrap();
    tags::set_rating(&conn, two, 4.0).unwrap();
    tags::set_title(&conn, two, "Second").unwrap();
    query::set_progress(&conn, one, 2, true, true, 5).unwrap();
    let queue = collections::create(&conn, "Queue").unwrap();
    collections::add(&conn, queue, &[two, one]).unwrap();
    tags::save_search(&conn, "hats", "female:big_hat").unwrap();
    let file = tmp.path().join("export.json");
    assert_eq!(export::export_library_to(&conn, &file).unwrap(), 2);

    // A second machine: same files under another folder name for one of them, fresh database.
    let other = tmp.path().join("other");
    fs::create_dir_all(&other).unwrap();
    fs::rename(lib.join("[akane] One"), other.join("Renamed elsewhere")).unwrap();
    fs::rename(lib.join("Two"), other.join("Two")).unwrap();
    let mut conn2 = db::open(&tmp.path().join("second.db")).unwrap();
    db::add_root(
        &conn2,
        "library",
        other.to_str().unwrap(),
        db::RootRole::Library,
    )
    .unwrap();
    run(&mut conn2);
    let report = export::import_library_from(&mut conn2, &file).unwrap();
    assert_eq!(
        report,
        export::ImportReport {
            matched: 2,
            unmatched: 0
        }
    );
    let one2 = id_of(&conn2, "Renamed elsewhere");
    let g = query::gallery(&conn2, one2).unwrap().unwrap();
    assert_eq!(
        (g.favorite, g.finished, g.read_count, g.last_page),
        (true, true, 1, 2)
    );
    assert!(tags::for_gallery(&conn2, one2)
        .unwrap()
        .iter()
        .any(|t| t.label() == "female:big hat" && t.source == tags::SOURCE_USER));
    let g2 = query::gallery(&conn2, id_of(&conn2, "Two"))
        .unwrap()
        .unwrap();
    assert_eq!((g2.rating, g2.title.as_str()), (4.0, "Second"));
    let spec = query::ListSpec {
        collection: Some(collections::list(&conn2).unwrap()[0].id),
        sort: query::SortKey::Collection,
        desc: false,
        ..Default::default()
    };
    assert_eq!(query::list_ids(&conn2, &spec).unwrap(), [g2.id, one2]);
    assert_eq!(
        tags::saved_searches(&conn2).unwrap()[0].query,
        "female:big_hat"
    );
    // Importing twice changes nothing.
    export::import_library_from(&mut conn2, &file).unwrap();
    assert_eq!(
        tags::for_gallery(&conn2, one2).unwrap().len(),
        tags::for_gallery(&conn, one).unwrap().len()
    );

    let dir = tmp.path().join("backups");
    assert!(export::backup_if_due(&conn, &dir, 7, 2).unwrap().is_some());
    assert!(export::backup_if_due(&conn, &dir, 7, 2).unwrap().is_none());
    // Ten, nine and eight days old, and a file of the user's own with a name much like it.
    let day = query::today();
    for old in [day - 10, day - 9, day - 8, 2026] {
        fs::write(dir.join(format!("library-{old}.json")), "{}").unwrap();
    }
    fs::remove_file(dir.join(format!("library-{}.json", query::today()))).unwrap();
    assert!(export::backup_if_due(&conn, &dir, 7, 2).unwrap().is_some());
    let mut left: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    let mut expect = [
        "library-2026.json".to_string(),
        format!("library-{}.json", day - 8),
        format!("library-{day}.json"),
    ];
    expect.sort();
    assert_eq!(left, expect);

    // In a folder of the user's; in the data folder when that one can't be written.
    let (own, standard) = (tmp.path().join("own"), tmp.path().join("standard"));
    let (said, trouble) = export::back_up(&conn, Some(&own), &standard, 7, 2);
    assert!(said.unwrap().starts_with("Backup saved") && !trouble);
    assert!(own.join(format!("library-{day}.json")).exists() && !standard.exists());
    assert_eq!(
        export::back_up(&conn, Some(&own), &standard, 7, 2),
        (None, false)
    );
    let away = tmp.path().join("a file");
    fs::write(&away, "").unwrap();
    let (said, trouble) = export::back_up(&conn, Some(&away.join("x")), &standard, 7, 2);
    assert!(said.unwrap().contains("Saved instead") && trouble);
    assert!(standard.join(format!("library-{day}.json")).exists());
    // Not said again at every start while there is a recent one.
    let (said, trouble) = export::back_up(&conn, Some(&away.join("x")), &standard, 7, 2);
    assert!(said.unwrap().contains("recent one") && !trouble);
}

#[test]
fn export_gallery_with_metadata_leaves_the_original_alone() {
    let (tmp, mut conn, lib) = setup();
    make_gallery(&lib.join("[akane] Story (moon saga) [English]"), 3, 4);
    run(&mut conn);
    let id = id_of(&conn, "[akane] Story (moon saga) [English]");
    let dest = tmp.path().join("out");
    let cbz = export::export_gallery(&conn, id, &lib, &dest, true).unwrap();
    let mut zip = zip::ZipArchive::new(fs::File::open(&cbz).unwrap()).unwrap();
    let names: Vec<String> = (0..zip.len())
        .map(|i| zip.by_index(i).unwrap().name().unwrap().to_string())
        .collect();
    assert_eq!(
        names,
        [
            "001.jpg",
            "002.jpg",
            "003.jpg",
            "ComicInfo.xml",
            "info.json"
        ]
    );
    let folder = export::export_gallery(&conn, id, &lib, &dest, false).unwrap();
    let xml = fs::read_to_string(folder.join("ComicInfo.xml")).unwrap();
    assert!(
        xml.contains("<Title>Story</Title>")
            && xml.contains("<Writer>akane</Writer>")
            && xml.contains("language:english")
    );
    assert_eq!(
        fs::read(folder.join("002.jpg")).unwrap(),
        fs::read(
            lib.join("[akane] Story (moon saga) [English]")
                .join("002.jpg")
        )
        .unwrap()
    );
    // The exported copy round-trips: scanning it imports the same title and tags from its sidecars.
    let mut conn2 = db::open(&tmp.path().join("second.db")).unwrap();
    db::add_root(&conn2, "out", dest.to_str().unwrap(), db::RootRole::Library).unwrap();
    run(&mut conn2);
    let labels = |c: &Connection, g: i64| {
        tags::for_gallery(c, g)
            .unwrap()
            .iter()
            .map(|t| t.label())
            .collect::<Vec<_>>()
    };
    for g in query::list_ids(&conn2, &query::ListSpec::default()).unwrap() {
        assert_eq!(labels(&conn2, g), labels(&conn, id));
        assert_eq!(query::gallery(&conn2, g).unwrap().unwrap().page_count, 3);
    }
    // The library folder itself was only read.
    assert_eq!(
        fs::read_dir(lib.join("[akane] Story (moon saga) [English]"))
            .unwrap()
            .count(),
        3
    );
}

#[test]
fn problems_fix_extension_and_repair() {
    let (_tmp, mut conn, lib) = setup();
    let dir = lib.join("Broken");
    make_gallery(&dir, 2, 3);
    // Page 3 is a PNG wearing a .jpg extension; page 4 is a JPEG cut short.
    let png = {
        let img = image::RgbImage::from_pixel(30, 40, image::Rgb([9, 99, 199]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    };
    fs::write(dir.join("003.jpg"), &png).unwrap();
    let whole = jpeg(8, 200, 260);
    fs::write(dir.join("004.jpg"), &whole[..whole.len() / 2]).unwrap();
    run(&mut conn);
    let id = id_of(&conn, "Broken");
    let roots = vec![(1i64, lib.clone())];

    // Limited to other galleries, nothing is read here.
    assert_eq!(
        problems::verify_extensions(&conn, &roots, Some(&[id + 1000]), &Default::default())
            .unwrap(),
        (0, 0)
    );
    let (checked, found) =
        problems::verify_extensions(&conn, &roots, Some(&[id]), &Default::default()).unwrap();
    assert_eq!((checked, found), (4, 1));
    problems::record(
        &conn,
        id,
        3,
        "damaged",
        "only part of the image could be read",
    )
    .unwrap();
    let list = problems::list(&conn).unwrap();
    assert_eq!(
        list.iter()
            .map(|p| (p.kind.as_str(), p.filename.as_str()))
            .collect::<Vec<_>>(),
        [("damaged", "004.jpg"), ("wrong_extension", "003.jpg")]
    );

    problems::fix_extension(
        &conn,
        &problems::get(&conn, id, 2, "wrong_extension").unwrap(),
        &lib,
    )
    .unwrap();
    assert!(dir.join("003.png").exists() && !dir.join("003.jpg").exists());
    problems::repair(
        &conn,
        &problems::get(&conn, id, 3, "damaged").unwrap(),
        &lib,
    )
    .unwrap();
    assert_eq!(
        fs::read(dir.join("004.jpg.bak")).unwrap(),
        &whole[..whole.len() / 2]
    );
    let fixed = pandeh_core::formats::decode(&fs::read(dir.join("004.jpg")).unwrap()).unwrap();
    assert_eq!((fixed.img.w, fixed.img.h, fixed.damaged), (200, 260, false));
    assert!(problems::list(&conn).unwrap().is_empty());

    // The rescan keeps the gallery (same folder), sees the new names, and ignores the .bak.
    let r = run(&mut conn);
    assert_eq!((r.added, r.updated, r.missing), (0, 1, 0));
    let names: Vec<String> = query::pages(&conn, id)
        .unwrap()
        .into_iter()
        .map(|p| p.filename)
        .collect();
    assert_eq!(names, ["001.jpg", "002.jpg", "003.png", "004.jpg"]);
}

#[test]
fn a_wrong_extension_whose_right_name_is_taken_is_listed_as_that() {
    let (_tmp, mut conn, lib) = setup();
    let dir = lib.join("Twice");
    make_gallery(&dir, 2, 5);
    // 001.jpg is really a PNG, and 001.png is there too: the same page twice.
    let png = {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(30, 40, image::Rgb([9, 99, 199]))
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    };
    fs::write(dir.join("001.jpg"), &png).unwrap();
    fs::write(dir.join("001.png"), &png).unwrap();
    run(&mut conn);
    let id = id_of(&conn, "Twice");
    problems::verify_extensions(
        &conn,
        &[(1i64, lib.clone())],
        Some(&[id]),
        &Default::default(),
    )
    .unwrap();
    let p = problems::list(&conn)
        .unwrap()
        .into_iter()
        .find(|p| p.kind == "wrong_extension")
        .unwrap();
    assert!(problems::fix_extension(&conn, &p, &lib)
        .unwrap_err()
        .to_string()
        .contains("already exists"));
    // Both files left as they were; the problem is now that the name is taken.
    assert!(dir.join("001.jpg").exists() && dir.join("001.png").exists());
    let list = problems::list(&conn).unwrap();
    assert_eq!(
        list.iter()
            .map(|p| (p.kind.as_str(), p.filename.as_str(), p.detail.as_str()))
            .collect::<Vec<_>>(),
        [("name_taken", "001.jpg", "001.png")]
    );
    assert!(problems::listed(&conn, id, p.page, "name_taken"));
    // Deleting the wrongly named copy leaves the other, and the rescan has one page fewer.
    problems::remove_copy(
        &conn,
        &list[0],
        &lib,
        pandeh_core::trash::DeleteMode::Permanent,
    )
    .unwrap();
    assert!(!dir.join("001.jpg").exists() && dir.join("001.png").exists());
    assert!(problems::list(&conn).unwrap().is_empty());
    run(&mut conn);
    let names: Vec<String> = query::pages(&conn, id)
        .unwrap()
        .into_iter()
        .map(|p| p.filename)
        .collect();
    assert_eq!(names, ["001.png", "002.jpg"]);
}

#[test]
fn wrong_extensions_inside_an_archive_are_found_and_fixed_without_touching_the_rest() {
    use std::io::Write;
    let (_tmp, mut conn, lib) = setup();
    let png = {
        let img = image::RgbImage::from_pixel(30, 40, image::Rgb([9, 99, 199]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    };
    // 002.jpg is really a PNG (compressed in the archive); sub/003.jpg is a PNG whose
    // right name, sub/003.png, is already taken by another page.
    let pages: Vec<(&str, Vec<u8>, bool)> = vec![
        ("001.jpg", jpeg(1, 60, 80), false),
        ("002.jpg", png.clone(), true),
        ("sub/003.jpg", png.clone(), false),
        ("sub/003.png", png.clone(), false),
    ];
    let file = lib.join("Packed.cbz");
    {
        let mut zip = zip::ZipWriter::new(fs::File::create(&file).unwrap());
        zip.set_comment("kept").unwrap();
        for (name, bytes, deflate) in &pages {
            let method = if *deflate {
                zip::CompressionMethod::Deflated
            } else {
                zip::CompressionMethod::Stored
            };
            zip.start_file(
                *name,
                zip::write::SimpleFileOptions::default().compression_method(method),
            )
            .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }
    let old_date =
        std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_500_000_000);
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(old_date)
        .unwrap();
    run(&mut conn);
    let id: i64 = conn
        .query_row(
            "SELECT id FROM galleries WHERE path='Packed.cbz'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let roots = vec![(1i64, lib.clone())];

    let (checked, found) =
        problems::verify_extensions(&conn, &roots, Some(&[id]), &Default::default()).unwrap();
    assert_eq!((checked, found), (4, 2));
    let list = problems::list(&conn).unwrap();
    let (fixed, skipped) = problems::fix_archive_extensions(&conn, &list, &lib).unwrap();
    assert_eq!(fixed, 1);
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert!(skipped[0].contains("sub/003.png already exists"));

    // Same entries, same bytes, same order; only the one name changed. The comment and date stay.
    let mut zip = zip::ZipArchive::new(fs::File::open(&file).unwrap()).unwrap();
    assert_eq!(zip.comment(), b"kept");
    let names: Vec<String> = (0..zip.len())
        .map(|i| zip.name_for_index(i).unwrap().unwrap().to_string())
        .collect();
    assert_eq!(names, ["001.jpg", "002.png", "sub/003.jpg", "sub/003.png"]);
    for (i, (_, bytes, _)) in pages.iter().enumerate() {
        let mut out = Vec::new();
        std::io::Read::read_to_end(&mut zip.by_index(i).unwrap(), &mut out).unwrap();
        assert_eq!(&out, bytes);
    }
    drop(zip);
    assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), old_date);
    assert!(!lib.join("Packed.cbz.tmp").exists());

    // The fixed one is off the list, the one left is still on it, and a rescan agrees with
    // what the fix wrote (same gallery, nothing to change).
    let left: Vec<String> = problems::list(&conn)
        .unwrap()
        .into_iter()
        .map(|p| p.filename)
        .collect();
    assert_eq!(left, ["sub/003.jpg"]);
    let r = run(&mut conn);
    assert_eq!((r.added, r.missing), (0, 0));
    let names: Vec<String> = query::pages(&conn, id)
        .unwrap()
        .into_iter()
        .map(|p| p.filename)
        .collect();
    assert_eq!(names, ["001.jpg", "002.png", "sub/003.jpg", "sub/003.png"]);
    // The one left is listed as what it is now: its right name is taken.
    let left = &problems::list(&conn).unwrap()[0];
    assert_eq!(
        (left.kind.as_str(), left.detail.as_str()),
        ("name_taken", "sub/003.png")
    );
}

#[test]
fn duplicates_exact_and_ignored_and_stats() {
    let (_tmp, mut conn, lib) = setup();
    make_gallery(&lib.join("[akane] Original [English]"), 3, 1);
    make_gallery(&lib.join("Other [English]"), 5, 20);
    run(&mut conn);
    // A byte-for-byte copy.
    fs::create_dir_all(lib.join("Copy")).unwrap();
    for e in fs::read_dir(lib.join("[akane] Original [English]"))
        .unwrap()
        .flatten()
    {
        fs::copy(e.path(), lib.join("Copy").join(e.file_name())).unwrap();
    }
    run(&mut conn);
    let (a, b) = (
        id_of(&conn, "[akane] Original [English]"),
        id_of(&conn, "Copy"),
    );
    let found = dupes::find(&conn, 6).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].ids.clone(), found[0].exact), (vec![a, b], true));

    // Near duplicates come from cover hashes; two galleries with nearly the same hash and page count pair up.
    let other = id_of(&conn, "Other [English]");
    conn.execute(
        "INSERT INTO cover_hashes(gallery_id, hash, key) VALUES (?1, ?2, 'x'), (?3, ?4, 'y')",
        pandeh_core::rusqlite::params![
            a,
            0x0F0F_1234_5678_9ABCi64,
            other,
            0x0F0F_1234_5678_9ABFi64
        ],
    )
    .unwrap();
    assert!(
        dupes::find(&conn, 6).unwrap().iter().all(|g| g.exact),
        "page counts 3 and 5 differ too much"
    );
    conn.execute("UPDATE galleries SET page_count=3 WHERE id=?1", [other])
        .unwrap();
    let groups = dupes::find(&conn, 6).unwrap();
    assert_eq!(
        (groups[1].ids.clone(), groups[1].exact),
        (vec![a.min(other), a.max(other)], false)
    );
    assert!(
        groups[0].score > groups[1].score,
        "identical files rank first"
    );
    assert!(
        groups[1].reasons.contains(&"same page count".to_string()),
        "{:?}",
        groups[1].reasons
    );
    // The duplicates of one gallery: only the groups it is in.
    assert_eq!(
        dupes::find_for(&conn, 6, &[other]).unwrap(),
        [groups[1].clone()]
    );
    assert_eq!(
        dupes::find_for(&conn, 6, &[b]).unwrap(),
        [groups[0].clone()]
    );
    // Saved a second time ("… (1)"): ranked higher.
    let near_score = groups[1].score;
    conn.execute(
        "UPDATE galleries SET folder_name='[akane] Original [English] (1)' WHERE id=?1",
        [other],
    )
    .unwrap();
    let twice = dupes::find(&conn, 6).unwrap();
    let g = twice.iter().find(|g| !g.exact).expect("still a pair");
    assert!(
        g.score > near_score && g.reasons.contains(&"a name ending in (n)".to_string()),
        "{g:?}"
    );
    // One of them tagged "already uploaded" on the site: ranked higher, also when the tag came
    // after the group was kept, and counted once.
    dupes::save(&conn, &twice, None, 0).unwrap();
    let near = |groups: Vec<dupes::Group>| groups.into_iter().find(|g| !g.exact).unwrap();
    assert_eq!(near(dupes::saved(&conn).unwrap()), *g);
    conn.execute_batch(&format!(
        "INSERT INTO tags(id, namespace, name) VALUES (9001, 'other', 'already uploaded');
         INSERT INTO gallery_tags(gallery_id, tag_id) VALUES ({other}, 9001);"
    ))
    .unwrap();
    assert!(dupes::already_uploaded(&conn, other).unwrap());
    assert!(!dupes::already_uploaded(&conn, a).unwrap());
    let mut groups = dupes::saved(&conn).unwrap();
    let said = near(groups.clone());
    assert!(
        said.score > g.score && said.reasons.last().unwrap().contains("already uploaded"),
        "{said:?}"
    );
    dupes::rank_reposts(&conn, &mut groups).unwrap();
    assert_eq!(near(groups), said);
    // Grouped as a translation: the tag isn't about that.
    let mut apart = vec![g.clone()];
    apart[0].reasons.push("another language".to_string());
    dupes::rank_reposts(&conn, &mut apart).unwrap();
    assert_eq!(apart[0].score, g.score);
    dupes::ignore(&conn, &[a, other]).unwrap();
    assert_eq!(dupes::find(&conn, 6).unwrap().len(), 1);

    query::set_progress(&conn, a, 2, true, true, query::today()).unwrap();
    let s = stats::collect(&conn).unwrap();
    assert_eq!(
        (
            s.galleries,
            s.pages,
            s.finished,
            s.unread,
            s.pages_read_total
        ),
        (3, 9, 1, 2, 1)
    );
    assert_eq!(s.most_read[0].2, 1);
    assert_eq!(s.pages_by_day, [(query::today(), 1)]);
    assert!(s
        .top_tags
        .iter()
        .any(|(ns, tags)| ns == "artist" && tags[0] == ("akane".to_string(), 1)));
    assert_eq!(s.growth.iter().map(|g| g.1).sum::<i64>(), 3);
    let listed = s
        .top_tags
        .iter()
        .find(|(ns, _)| ns == "artist")
        .map_or(0, |(_, t)| t.len()) as i64;
    assert_eq!(s.artists, listed);
}

#[test]
fn page_cache_serves_reads_and_evicts_oldest() {
    let tmp = tempfile::tempdir().unwrap();
    let lib = tmp.path().join("lib");
    make_gallery(&lib.join("G"), 3, 2);
    pagecache::init(tmp.path().join("pages"), 1 << 20);
    let src = |n: usize| {
        pandeh_core::io::PageSource::new(&lib, "G", scan::KIND_FOLDER, &format!("{n:03}.jpg"))
            .cached(pagecache::key("fp", n as i64, 1, 1))
    };
    let first = pandeh_core::io::read_page(&src(1)).unwrap();
    assert!(pagecache::contains(&pagecache::key("fp", 1, 1, 1)));
    // With the source gone, the page still comes from the local cache.
    fs::remove_file(lib.join("G").join("001.jpg")).unwrap();
    assert_eq!(pandeh_core::io::read_page(&src(1)).unwrap(), first);
    assert!(pandeh_core::io::read_page(&src(9)).is_err());

    let progress = pagecache::Prefetch::default();
    pagecache::prefetch(vec![src(1), src(2), src(3), src(9)], &progress);
    use std::sync::atomic::Ordering::Relaxed;
    assert_eq!(
        (progress.done.load(Relaxed), progress.failed.load(Relaxed)),
        (4, 1)
    );
    assert!(pagecache::contains(&pagecache::key("fp", 3, 1, 1)));

    // Shrinking the cap evicts the least recently used files.
    std::thread::sleep(std::time::Duration::from_millis(30));
    pandeh_core::io::read_page(&src(3)).unwrap();
    pagecache::set_cap(first.len() as u64 + 200);
    assert!(pagecache::contains(&pagecache::key("fp", 3, 1, 1)));
    assert!(!pagecache::contains(&pagecache::key("fp", 1, 1, 1)));
    assert!(pagecache::usage().0 <= first.len() as u64 + 200);
}

#[test]
fn upgrading_keeps_the_lookup_queue_and_links_and_exports_carry_every_link() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    {
        // A database from before lookups had several sites: one queue row per gallery, one link.
        let conn = db::open(&path).unwrap();
        conn.execute_batch(
            "DROP TABLE gallery_sources; DROP TABLE lookup_queue;
             CREATE TABLE lookup_queue(gallery_id INTEGER PRIMARY KEY REFERENCES galleries(id) ON DELETE CASCADE, site TEXT NOT NULL,
               state TEXT NOT NULL DEFAULT 'pending', remote TEXT NOT NULL DEFAULT '', confidence REAL NOT NULL DEFAULT 0,
               attempts INTEGER NOT NULL DEFAULT 0, detail TEXT NOT NULL DEFAULT '', queued_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);",
        )
        .unwrap();
        // Schema 6: before the multi-site lookup migration.
        conn.execute("PRAGMA user_version=6", []).unwrap();
        let root = db::add_root(&conn, "lib", "x", db::RootRole::Library).unwrap();
        for (i, url) in [(1, Some("https://e-hentai.org/g/1/a/")), (2, None)] {
            conn.execute(
                "INSERT INTO galleries(id, root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at, source_url)
                 VALUES (?1, ?2, ?1, ?1, ?1, ?1, 1, 0, 0, 0, ?3)",
                pandeh_core::rusqlite::params![i, root, url],
            )
            .unwrap();
        }
        conn.execute("INSERT INTO lookup_queue(gallery_id, site, state, queued_at, updated_at) VALUES (2, 'e-hentai', 'review', 5, 5)", []).unwrap();
    }
    let conn = db::open(&path).unwrap();
    let row: (String, String, String) = conn
        .query_row(
            "SELECT site, state, then_sites FROM lookup_queue WHERE gallery_id=2",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(row, ("e-hentai".into(), "review".into(), String::new()));
    assert_eq!(
        db::sources(&conn, 1).unwrap(),
        [(
            "https://e-hentai.org/g/1/a/".to_string(),
            "e-hentai".to_string()
        )]
    );

    // A second link is kept beside the first, which stays the main one; exports carry both.
    db::add_source(&conn, 1, "https://exhentai.org/g/1/a/", "exhentai").unwrap();
    let main: String = conn
        .query_row("SELECT source_url FROM galleries WHERE id=1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(main, "https://e-hentai.org/g/1/a/");
    let doc = export::export_library(&conn).unwrap();
    assert_eq!(
        export::export_library_for(&conn, Some(&[2])).unwrap()["galleries"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let mut fresh = db::open_in_memory().unwrap();
    let root = db::add_root(&fresh, "lib", "y", db::RootRole::Library).unwrap();
    fresh
        .execute("INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, '1', '1', '1', '1', 1, 0, 0, 0)", [root])
        .unwrap();
    export::import_library(&mut fresh, &doc).unwrap();
    let id: i64 = fresh
        .query_row("SELECT id FROM galleries", [], |r| r.get(0))
        .unwrap();
    assert_eq!(db::sources(&fresh, id).unwrap().len(), 2);
}

#[test]
fn an_upgrade_cut_short_is_done_again_and_a_missing_column_is_put_back() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let version = |c: &Connection| -> i64 {
        c.query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap()
    };
    let latest = version(&db::open(&path).unwrap());
    let has = |c: &Connection| c.prepare("SELECT rename_to FROM downloads").is_ok();

    // As one cut short before 1.0 left it: the version written, its column not.
    let conn = db::open(&path).unwrap();
    conn.execute_batch("ALTER TABLE downloads DROP COLUMN rename_to")
        .unwrap();
    assert!(!has(&conn));
    drop(conn);
    let conn = db::open(&path).unwrap();
    assert!(has(&conn));

    // A step that fails (here version 21: filling in needs gallery_sources) changes nothing,
    // its version included.
    conn.execute_batch(
        "ALTER TABLE galleries DROP COLUMN meta_site;
         ALTER TABLE gallery_sources RENAME TO away;
         PRAGMA user_version=20;",
    )
    .unwrap();
    drop(conn);
    assert!(db::open(&path).is_err());
    let raw = Connection::open(&path).unwrap();
    assert_eq!(version(&raw), 20);
    assert!(raw.prepare("SELECT meta_site FROM galleries").is_err());
    raw.execute_batch("ALTER TABLE away RENAME TO gallery_sources")
        .unwrap();
    drop(raw);
    // Once it can, it is all done.
    let conn = db::open(&path).unwrap();
    assert_eq!(version(&conn), latest);
    assert!(conn.prepare("SELECT meta_site FROM galleries").is_ok());
}

#[test]
fn upgrading_tags_short_language_forms_already_in_the_library() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    {
        let conn = db::open(&path).unwrap();
        let root = db::add_root(&conn, "lib", "x", db::RootRole::Library).unwrap();
        for (i, name) in [
            (1, "[Akane] Garden [Eng]"),
            (2, "[Akane] Garden [English]"),
            (3, "[Akane] Garden"),
        ] {
            conn.execute(
                "INSERT INTO galleries(id, root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at)
                 VALUES (?1, ?2, ?3, ?3, 'Changed by a lookup', ?1, 1, 0, 0, 0)",
                pandeh_core::rusqlite::params![i, root, name],
            )
            .unwrap();
        }
        tags::add(&conn, 2, "language", "english", tags::SOURCE_IMPORTED).unwrap();
        conn.execute("PRAGMA user_version=7", []).unwrap();
    }
    let conn = db::open(&path).unwrap();
    let langs = |id: i64| {
        tags::for_gallery(&conn, id)
            .unwrap()
            .into_iter()
            .filter(|t| t.namespace == "language")
            .map(|t| t.name)
            .collect::<Vec<_>>()
    };
    assert_eq!(langs(1), ["english"]);
    assert_eq!(langs(2), ["english"]);
    assert!(langs(3).is_empty());
    // Nothing else is touched: a title set by a lookup stays.
    let title: String = conn
        .query_row("SELECT display_title FROM galleries WHERE id=1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(title, "Changed by a lookup");
}

#[test]
fn upgrading_drops_highlight_copies_and_turns_language_parodies_into_languages() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    {
        let conn = db::open(&path).unwrap();
        let root = db::add_root(&conn, "lib", "x", db::RootRole::Library).unwrap();
        conn.execute(
            "INSERT INTO galleries(id, root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at)
             VALUES (1, ?1, 'a', '[A] Garden (English)', 'Garden', 'f', 1, 0, 0, 0)",
            [root],
        )
        .unwrap();
        // As the old parser and the old highlight code left things.
        tags::add(&conn, 1, "parody", "english", tags::SOURCE_IMPORTED).unwrap();
        tags::add(&conn, 1, "parody", "english", tags::SOURCE_IMPORTED).unwrap();
        tags::add(&conn, 1, "language", "english", tags::SOURCE_IMPORTED).unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO tags(namespace, name) VALUES ('', 'english')",
            [],
        )
        .unwrap();
        let set: i64 = conn
            .query_row("SELECT id FROM tagsets LIMIT 1", [], |r| r.get(0))
            .unwrap();
        conn.execute(
            "INSERT INTO tag_styles(tagset_id, tag_id, color, weight, hidden) SELECT ?1, id, '#FFFFFF', 99, 0 FROM tags WHERE name='english'",
            [set],
        )
        .unwrap();
        conn.execute("PRAGMA user_version=8", []).unwrap();
    }
    let conn = db::open(&path).unwrap();
    let set: i64 = conn
        .query_row("SELECT id FROM tagsets LIMIT 1", [], |r| r.get(0))
        .unwrap();
    let labels: Vec<String> = pandeh_core::styles::styles(&conn, set)
        .unwrap()
        .iter()
        .map(|s| s.label())
        .collect();
    let labels: Vec<String> = labels
        .into_iter()
        .filter(|l| !l.starts_with("category:"))
        .collect();
    assert_eq!(labels, ["english"], "the categories aside");
    let tags: Vec<String> = tags::for_gallery(&conn, 1)
        .unwrap()
        .iter()
        .map(|t| t.label())
        .collect();
    assert_eq!(tags, ["language:english"]);
}

#[test]
fn a_newer_version_is_found_and_takes_over_the_older_ones_data() {
    let (_tmp, mut conn, lib) = setup();
    // v1: five pages. v2, re-downloaded under another name: the same five plus three, as a .cbz.
    make_gallery(&lib.join("[Artist] Ongoing Work [Ongoing]"), 5, 40);
    make_gallery(
        &lib.join("[Artist] Ongoing Work [Ongoing] [2024-05]"),
        8,
        40,
    );
    make_gallery(&lib.join("Something else"), 6, 90);
    run(&mut conn);
    pack::pack(&lib, "[Artist] Ongoing Work [Ongoing] [2024-05]").unwrap();
    run(&mut conn);
    let old = id_of(&conn, "[Artist] Ongoing Work [Ongoing]");
    let new = id_of(&conn, "[Artist] Ongoing Work [Ongoing] [2024-05].cbz");

    let found = versions::find(&conn, None).unwrap();
    assert_eq!(
        found,
        [versions::Version {
            older: old,
            newer: new,
            shared: 5,
            older_pages: 5,
            newer_pages: 8,
            older_missing: false,
            contained: false,
            by_content: false
        }]
    );
    assert_eq!(versions::find(&conn, Some(&[new])).unwrap().len(), 1);
    assert!(
        versions::find(&conn, Some(&[id_of(&conn, "Something else")]))
            .unwrap()
            .is_empty()
    );

    // The user's data on the old copy: rating, favorite, a tag, a collection, a link, read to page 4.
    conn.execute(
        "UPDATE galleries SET rating=5, favorite=1 WHERE id=?1",
        [old],
    )
    .unwrap();
    tags::add(&conn, old, "female", "glasses", tags::SOURCE_USER).unwrap();
    let col = collections::create(&conn, "Favorites").unwrap();
    collections::add(&conn, col, &[old]).unwrap();
    db::add_source(&conn, old, "https://e-hentai.org/g/1/abc/", "e-hentai").unwrap();
    query::set_progress(&conn, old, 3, false, true, query::today()).unwrap();
    // Said beside the copy, all of what carrying over moves; nothing on the untouched one.
    assert_eq!(
        versions::user_data(&conn, old).unwrap().describe(),
        "rated 5 · favorite · 1 tag you added · in 1 collection · 1 site link · read to page 4"
    );
    assert_eq!(versions::user_data(&conn, new).unwrap().describe(), "");

    let done = versions::carry_over(&conn, old, new).unwrap();
    assert_eq!(
        (done.tags > 0, done.collections, done.links, done.page),
        (true, 1, 1, Some(3))
    );
    let (rating, fav, page): (i64, i64, i64) = conn
        .query_row(
            "SELECT rating, favorite, last_page FROM galleries WHERE id=?1",
            [new],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((rating, fav, page), (5, 1, 3));
    assert!(tags::for_gallery(&conn, new)
        .unwrap()
        .iter()
        .any(|t| t.label() == "female:glasses"));
    assert_eq!(db::sources(&conn, new).unwrap().len(), 1);

    // Recorded, then taken back: the newer copy is as it was, the older one off the queue.
    trash::queue(&conn, old).unwrap();
    let entry = history::record_carry(&conn, old, new, &done, true, "test").unwrap();
    let msg = history::undo(&mut conn, entry).unwrap();
    assert!(msg.starts_with("Undone"), "{msg}");
    assert_eq!(versions::user_data(&conn, new).unwrap().describe(), "");
    assert!(!internal::has(&conn, new, internal::CARRIED_OVER).unwrap());
    assert!(trash::queued(&conn).unwrap().is_empty());
    assert!(history::undo(&mut conn, entry).is_err(), "only once");

    // The other way round, the older copy kept: what is the user's on the newer one moves to
    // it, but not its link (to a version this copy isn't), and the newer one is queued.
    conn.execute(
        "UPDATE galleries SET rating=0, user_comment='' WHERE id=?1",
        [old],
    )
    .unwrap();
    conn.execute("UPDATE galleries SET rating=4 WHERE id=?1", [new])
        .unwrap();
    db::add_source(&conn, new, "https://e-hentai.org/g/2/def/", "e-hentai").unwrap();
    // Read past the older copy's end: it continues at its last page.
    conn.execute(
        "UPDATE galleries SET last_page=6, last_read_at=9000000000000 WHERE id=?1",
        [new],
    )
    .unwrap();
    let used = versions::keep_older(&conn, new, old).unwrap();
    assert!(used.queued && used.carried.links == 0);
    let kept: (f64, i64) = conn
        .query_row(
            "SELECT rating, last_page FROM galleries WHERE id=?1",
            [old],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(kept, (4.0, 4));
    assert_eq!(db::sources(&conn, old).unwrap().len(), 1);
    assert_eq!(trash::queued(&conn).unwrap().len(), 1);
    let entry = history::list(&conn, 1).unwrap()[0].id;
    history::undo(&mut conn, entry).unwrap();
    assert!(trash::queued(&conn).unwrap().is_empty());
    conn.execute(
        "UPDATE galleries SET rating=0, last_page=0, last_read_at=NULL WHERE id=?1",
        [new],
    )
    .unwrap();

    let done = versions::carry_over(&conn, old, new).unwrap();
    assert_eq!(done.tags_added.len(), done.tags);

    // Once the old copy is gone from disk, the pair is still found, and its row can be forgotten.
    fs::remove_dir_all(lib.join("[Artist] Ongoing Work [Ongoing]")).unwrap();
    run(&mut conn);
    assert!(versions::find(&conn, None).unwrap()[0].older_missing);
    assert!(versions::forget_missing(&conn, old).unwrap());
    assert!(versions::find(&conn, None).unwrap().is_empty());
}

#[test]
fn every_older_copy_is_paired_with_the_newest_and_the_site_has_its_say() {
    let (_tmp, mut conn, lib) = setup();
    // An ongoing work downloaded four times, the last without its chapters in the name; a
    // chapter of it on its own; and another work's pages in a compilation.
    for (name, pages) in [
        ("[Artist] Harbor Ch. 1-3", 5),
        ("[Artist] Harbor Ch. 1-5", 9),
        ("[Artist] Harbor Ch. 1-8", 14),
        ("[Artist] Harbor", 30),
    ] {
        make_gallery(&lib.join(name), pages, 40);
    }
    make_gallery(&lib.join("[Artist] Lantern"), 4, 150);
    make_gallery(&lib.join("[Artist] Collected Stories"), 20, 150);
    run(&mut conn);
    let [a, b, c, newest] = [
        "Harbor Ch. 1-3",
        "Harbor Ch. 1-5",
        "Harbor Ch. 1-8",
        "Harbor",
    ]
    .map(|n| id_of(&conn, &format!("[Artist] {n}")));
    let (lantern, stories) = (
        id_of(&conn, "[Artist] Lantern"),
        id_of(&conn, "[Artist] Collected Stories"),
    );
    let look = |conn: &rusqlite::Connection| {
        let mut found: Vec<(i64, i64, usize, bool)> =
            versions::to_newest(conn, versions::find(conn, None).unwrap())
                .unwrap()
                .iter()
                .map(|v| (v.older, v.newer, v.shared, v.contained))
                .collect();
        found.sort_by_key(|v| (v.3, v.2));
        found
    };
    // Each with the newest, though it has over twice the pages; the other title's is a chapter.
    let all = [
        (a, newest, 5, false),
        (b, newest, 9, false),
        (c, newest, 14, false),
        (lantern, stories, 4, true),
    ];
    assert_eq!(look(&conn), all);

    // Said not to be a version of the newest: not offered for the one below it instead.
    let entry = history::not_related(&conn, "not versions", &[a, newest], "test").unwrap();
    assert_eq!(look(&conn), all[1..]);
    history::undo(&mut conn, entry).unwrap();
    assert_eq!(look(&conn), all);

    // What the site says: nothing yet; then the newest's gallery (30) began as 10, and b is
    // linked to version 20 of it, c to the same one, a to nothing.
    use pandeh_core::chain::{self, Says};
    assert_eq!(chain::says(&conn, a, newest).unwrap(), None);
    chain::record(&conn, newest, 30, 10, 30, "", 1).unwrap();
    chain::record(&conn, b, 20, 10, 30, "", 1).unwrap();
    chain::record(&conn, c, 30, 10, 30, "", 1).unwrap();
    let says = |o| chain::says(&conn, o, newest).unwrap();
    assert_eq!(says(a), Some(Says::HasEarlier));
    assert_eq!(says(b), Some(Says::Versions));
    assert_eq!(says(c), Some(Says::SameGallery));
    chain::record(&conn, c, 40, 10, 40, "", 1).unwrap();
    assert_eq!(chain::says(&conn, c, newest).unwrap(), Some(Says::OtherWay));
    // Linked to a gallery of its own: the site has them apart.
    chain::record(&conn, a, 77, 77, 77, "", 1).unwrap();
    assert_eq!(chain::says(&conn, a, newest).unwrap(), None);
}

#[test]
fn a_chapter_in_a_compilation_is_found_by_content_marked_and_taken_back() {
    let (_tmp, mut conn, lib) = setup();
    // A 4-page chapter, and a 12-page compilation holding the same files renamed (005 to 008).
    make_gallery(&lib.join("[Artist] Story Ch. 2"), 4, 100);
    let tank = lib.join("[Artist] Story [Tankoubon]");
    fs::create_dir_all(&tank).unwrap();
    for i in 0..12u32 {
        let bytes = if (4..8).contains(&i) {
            jpeg(100 + (i - 4), 60 + (i - 4), 80)
        } else {
            jpeg(300 + i, 90 + i, 80)
        };
        fs::write(tank.join(format!("{:03}.jpg", i + 1)), bytes).unwrap();
    }
    run(&mut conn);
    let (chapter, comp) = (
        id_of(&conn, "[Artist] Story Ch. 2"),
        id_of(&conn, "[Artist] Story [Tankoubon]"),
    );
    // By names: nothing (the compilation's 001 to 004 are other pictures).
    let by_name = versions::find(&conn, None).unwrap();
    assert!(by_name.is_empty(), "{by_name:?}");
    // By content: the chapter, all four pages, in a gallery three times its size.
    let roots: std::collections::HashMap<i64, std::path::PathBuf> = {
        let mut st = conn.prepare("SELECT id, path FROM roots").unwrap();
        st.query_map([], |r| {
            Ok((r.get(0)?, std::path::PathBuf::from(r.get::<_, String>(1)?)))
        })
        .unwrap()
        .flatten()
        .collect()
    };
    let found = versions::find_by_content(&conn, &roots, None, &by_name, &mut |_, _| true).unwrap();
    assert_eq!(
        found,
        [versions::Version {
            older: chapter,
            newer: comp,
            shared: 4,
            older_pages: 4,
            newer_pages: 12,
            older_missing: false,
            contained: true,
            by_content: true
        }]
    );
    // Hashes are kept: the pair lines up by them.
    assert_eq!(
        versions::kept_hashes(&conn, chapter).unwrap()[&0],
        versions::kept_hashes(&conn, comp).unwrap()[&4]
    );

    // Mark as chapter: tagged, off the list; undone: back as it was.
    let entry = history::mark_chapter(&conn, chapter, comp, "test").unwrap();
    assert!(internal::has(&conn, chapter, internal::IN_COMPILATION).unwrap());
    assert!(
        versions::find_by_content(&conn, &roots, None, &[], &mut |_, _| true)
            .unwrap()
            .is_empty()
    );
    history::undo(&mut conn, entry).unwrap();
    assert!(!internal::has(&conn, chapter, internal::IN_COMPILATION).unwrap());
    assert_eq!(
        versions::find_by_content(&conn, &roots, None, &[], &mut |_, _| true)
            .unwrap()
            .len(),
        1
    );

    // Not versions, and a pair ignored before the history was kept: both can be taken back.
    let entry = history::not_related(&conn, "not versions", &[chapter, comp], "test").unwrap();
    assert_eq!(
        history::ignored_pairs(&conn).unwrap(),
        [(chapter.min(comp), chapter.max(comp))]
    );
    history::undo(&mut conn, entry).unwrap();
    assert!(history::ignored_pairs(&conn).unwrap().is_empty());
    dupes::ignore(&conn, &[chapter, comp]).unwrap();
    assert!(history::unignore(&conn, comp, chapter).unwrap());
    assert_eq!(history::list(&conn, 10).unwrap().len(), 2);
}
#[test]
fn a_change_by_hand_is_undone_exactly_and_not_over_a_later_one() {
    let (_tmp, mut conn, lib) = setup();
    make_gallery(&lib.join("A"), 3, 10);
    make_gallery(&lib.join("B"), 3, 20);
    run(&mut conn);
    let (a, b) = (id_of(&conn, "A"), id_of(&conn, "B"));
    tags::add(&conn, a, "female", "glasses", tags::SOURCE_USER).unwrap();
    let col = collections::create(&conn, "Reading").unwrap();
    let state = |conn: &Connection, g: i64| -> (Vec<String>, i64, i64, bool) {
        let mut t: Vec<String> = tags::for_gallery(conn, g)
            .unwrap()
            .iter()
            .map(|t| t.label())
            .collect();
        t.sort();
        let (rating, fav): (i64, i64) = conn
            .query_row(
                "SELECT rating, favorite FROM galleries WHERE id=?1",
                [g],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let in_col: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM collection_items WHERE gallery_id=?1)",
                [g],
                |r| r.get(0),
            )
            .unwrap();
        (t, rating, fav, in_col)
    };
    let (before_a, before_b) = (state(&conn, a), state(&conn, b));

    // A bulk change to both: a tag off, a tag on, rated, favorite, into a collection, queued.
    let snap = history::capture(&conn, &[a, b]).unwrap();
    for g in [a, b] {
        conn.execute("DELETE FROM gallery_tags WHERE gallery_id=?1", [g])
            .unwrap();
        tags::add(&conn, g, "", "new tag", tags::SOURCE_USER).unwrap();
        conn.execute("UPDATE galleries SET rating=4, favorite=1 WHERE id=?1", [g])
            .unwrap();
        trash::queue(&conn, g).unwrap();
    }
    collections::add(&conn, col, &[a, b]).unwrap();
    let bulk = history::record_change(&conn, "tags", "bulk", &[a, b], snap).unwrap();

    // Then a change to B alone: the bulk one waits until that one is undone.
    let snap = history::capture(&conn, &[b]).unwrap();
    conn.execute("UPDATE galleries SET rating=1 WHERE id=?1", [b])
        .unwrap();
    let later = history::record_change(&conn, "rating", "B rated 1", &[b], snap).unwrap();
    let err = history::undo(&mut conn, bulk).unwrap_err().to_string();
    assert!(err.contains("B rated 1"), "{err}");
    history::undo(&mut conn, later).unwrap();
    assert_eq!(state(&conn, b).1, 4);
    history::undo(&mut conn, bulk).unwrap();
    assert_eq!((state(&conn, a), state(&conn, b)), (before_a, before_b));
    assert!(trash::queued(&conn).unwrap().is_empty());
    // Tag counts stay right after putting tags back.
    let count: i64 = conn
        .query_row(
            "SELECT count FROM tags WHERE namespace='' AND name='new tag'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);

    // A collection deleted comes back with its galleries, in order; one created goes again.
    collections::add(&conn, col, &[b, a]).unwrap();
    let before = history::capture_collection(&conn, col).unwrap();
    collections::delete(&conn, col).unwrap();
    let entry = history::record_collection(&conn, "deleted Reading", col, before).unwrap();
    history::undo(&mut conn, entry).unwrap();
    let order: Vec<i64> = conn
        .prepare("SELECT gallery_id FROM collection_items WHERE collection_id=?1 ORDER BY position")
        .unwrap()
        .query_map([col], |r| r.get(0))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(order, [b, a]);
    let made = collections::create(&conn, "Later").unwrap();
    let entry =
        history::record_collection(&conn, "created Later", made, serde_json::Value::Null).unwrap();
    history::undo(&mut conn, entry).unwrap();
    assert!(collections::list(&conn)
        .unwrap()
        .iter()
        .all(|c| c.id != made));

    // Only the newest are kept.
    db::set_setting(&conn, "undo_keep", "2").unwrap();
    history::prune(&conn).unwrap();
    assert_eq!(history::size(&conn).unwrap().0, 2);
}
#[test]
fn moves_and_packing_are_undone_on_disk() {
    let (tmp, mut conn, lib) = setup();
    let inbox = tmp.path().join("inbox");
    make_gallery(&inbox.join("New one"), 3, 40);
    make_gallery(&lib.join("Loose pages"), 3, 50);
    let inbox_root =
        db::add_root(&conn, "inbox", inbox.to_str().unwrap(), db::RootRole::Inbox).unwrap();
    run(&mut conn);
    let lib_root: i64 = conn
        .query_row(
            "SELECT id FROM roots WHERE path=?1",
            [lib.to_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    let (new, loose) = (id_of(&conn, "New one"), id_of(&conn, "Loose pages"));

    // Moved to the library, then back to the inbox.
    pandeh_core::inbox::move_to_library(&conn, new, lib_root).unwrap();
    let e = history::record_files(
        &conn,
        "moved",
        &[new],
        serde_json::json!([]),
        serde_json::json!({ "move": [[new, inbox_root, "New one"]] }),
    )
    .unwrap();
    assert!(lib.join("New one").exists());
    history::undo(&mut conn, e).unwrap();
    assert!(inbox.join("New one").exists() && !lib.join("New one").exists());
    let at: (i64, String) = conn
        .query_row(
            "SELECT root_id, path FROM galleries WHERE id=?1",
            [new],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(at, (inbox_root, "New one".to_string()));

    // Packed, then unpacked again: the same gallery, a folder once more.
    pack::pack_as(&lib, "Loose pages", "zip").unwrap();
    run(&mut conn);
    let e = history::record_files(
        &conn,
        "packed",
        &[loose],
        serde_json::json!([]),
        serde_json::json!({ "pack": [[loose, "unpack"]] }),
    )
    .unwrap();
    history::undo(&mut conn, e).unwrap();
    assert!(lib.join("Loose pages").is_dir() && !lib.join("Loose pages.zip").exists());
    assert_eq!(id_of(&conn, "Loose pages"), loose);
}
#[test]
fn galleries_gone_from_disk_are_forgotten_only_without_the_users_data() {
    let (_tmp, mut conn, lib) = setup();
    make_gallery(&lib.join("Plain"), 3, 60);
    make_gallery(&lib.join("Rated"), 3, 70);
    make_gallery(&lib.join("Tagged"), 3, 80);
    make_gallery(&lib.join("Commented"), 3, 90);
    run(&mut conn);
    conn.execute(
        "UPDATE galleries SET user_comment='Lent to a friend' WHERE folder_name='Commented'",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE galleries SET rating=3 WHERE folder_name='Rated'",
        [],
    )
    .unwrap();
    tags::add(&conn, id_of(&conn, "Tagged"), "", "mine", tags::SOURCE_USER).unwrap();
    for name in ["Plain", "Rated", "Tagged", "Commented"] {
        fs::remove_dir_all(lib.join(name)).unwrap();
    }
    run(&mut conn);
    assert_eq!(stats::collect(&conn).unwrap().missing, 4);
    assert_eq!(stats::gone_without_data(&conn).unwrap(), 1);
    assert_eq!(stats::forget_gone(&conn).unwrap(), 1);
    assert_eq!(stats::collect(&conn).unwrap().missing, 3);
    id_of(&conn, "Commented");
}
#[test]
fn pandehs_own_markers_stay_with_the_copy_they_describe() {
    let (_tmp, mut conn, lib) = setup();
    make_gallery(&lib.join("Scraped"), 5, 40);
    make_gallery(&lib.join("Archive"), 5, 41);
    run(&mut conn);
    let (old, new) = (id_of(&conn, "Scraped"), id_of(&conn, "Archive"));
    tags::add(&conn, old, "female", "glasses", tags::SOURCE_USER).unwrap();
    internal::set(&conn, old, internal::IMAGE_DOWNLOAD, true).unwrap();
    internal::set(&conn, old, internal::REVIEWED, true).unwrap();
    internal::set_update_way(&conn, old, Some(internal::UPDATE_BY_IMAGES)).unwrap();
    versions::carry_over(&conn, old, new).unwrap();
    // How to get its updates goes with the gallery, unless the newer copy has its own.
    let ways = |id| {
        [internal::UPDATE_BY_ARCHIVE, internal::UPDATE_BY_IMAGES]
            .map(|w| internal::has(&conn, id, w).unwrap())
    };
    assert_eq!(ways(new), [false, true]);
    internal::set_update_way(&conn, new, Some(internal::UPDATE_BY_ARCHIVE)).unwrap();
    versions::carry_over(&conn, old, new).unwrap();
    assert_eq!(ways(new), [true, false]);
    let has = |id, ns: &str, name: &str| {
        tags::for_gallery(&conn, id)
            .unwrap()
            .iter()
            .any(|t| t.namespace == ns && t.name == name)
    };
    assert!(has(new, "female", "glasses"), "your own tags move");
    assert!(
        !has(new, internal::NAMESPACE, internal::IMAGE_DOWNLOAD)
            && !has(new, internal::NAMESPACE, internal::REVIEWED),
        "markers about the old copy don't"
    );
    assert!(
        internal::has(&conn, new, internal::CARRIED_OVER).unwrap(),
        "it is marked as having received them"
    );
    assert!(
        has(old, internal::NAMESPACE, internal::IMAGE_DOWNLOAD),
        "the old copy keeps its own"
    );
}

#[test]
fn deleting_the_replaced_copy_gives_the_name_back_to_the_one_that_replaced_it() {
    let (_tmp, mut conn, lib) = setup();
    make_gallery(&lib.join("Work"), 3, 40);
    make_gallery(&lib.join("Work (2)"), 5, 41);
    make_gallery(&lib.join("Other"), 3, 42);
    make_gallery(&lib.join("Other (2)"), 3, 43);
    run(&mut conn);
    let (old, new) = (id_of(&conn, "Work"), id_of(&conn, "Work (2)"));
    db::add_source(&conn, old, "https://e-hentai.org/g/77/abc/", "e-hentai").unwrap();
    db::add_source(&conn, new, "https://exhentai.org/g/77/abc/", "exhentai").unwrap();
    // A different gallery that only looks like it: left alone.
    let (other, other2) = (id_of(&conn, "Other"), id_of(&conn, "Other (2)"));
    db::add_source(&conn, other, "https://e-hentai.org/g/1/a/", "e-hentai").unwrap();
    db::add_source(&conn, other2, "https://e-hentai.org/g/2/b/", "e-hentai").unwrap();

    trash::delete_gallery(&conn, old, &lib, trash::DeleteMode::Permanent).unwrap();
    trash::delete_gallery(&conn, other, &lib, trash::DeleteMode::Permanent).unwrap();
    let name = |id: i64| {
        conn.query_row("SELECT folder_name FROM galleries WHERE id=?1", [id], |r| {
            r.get::<_, String>(0)
        })
        .unwrap()
    };
    assert_eq!(name(new), "Work");
    assert!(lib.join("Work").exists() && !lib.join("Work (2)").exists());
    assert_eq!(name(other2), "Other (2)");
}

#[test]
fn renames_that_changed_nothing_no_longer_block_undo() {
    let (_tmp, mut conn, lib) = setup();
    make_gallery(&lib.join("One"), 2, 1);
    run(&mut conn);
    let id = id_of(&conn, "One");
    let before = history::capture(&conn, &[id]).unwrap();
    tags::set_rating(&conn, id, 4.0).unwrap();
    let rated = history::record_change(&conn, "rating", "Rated One", &[id], before).unwrap();
    // As Rename on an unchanged name kept it before.
    history::record_files(
        &conn,
        "Renamed One (C91) ☆.cbz to One (C91) ☆.cbz",
        &[id],
        serde_json::json!([]),
        serde_json::json!({ "rename": [id, "One"] }),
    )
    .unwrap();
    history::record_files(
        &conn,
        "Renamed Two to Three",
        &[],
        serde_json::json!([]),
        serde_json::json!({}),
    )
    .unwrap();
    assert!(history::undo(&mut conn, rated)
        .unwrap_err()
        .to_string()
        .contains("later change"));
    assert_eq!(history::drop_renames_to_itself(&conn).unwrap(), 1);
    let left: Vec<String> = history::list(&conn, 10)
        .unwrap()
        .into_iter()
        .map(|e| e.summary)
        .collect();
    assert!(
        left.contains(&"Renamed Two to Three".to_string())
            && left.contains(&"Rated One".to_string())
            && left.len() == 2
    );
    history::undo(&mut conn, rated).unwrap();
    assert_eq!(query::gallery(&conn, id).unwrap().unwrap().rating, 0.0);
}

#[test]
fn the_delete_queue_says_which_galleries_waited_too_long() {
    let tmp = tempfile::tempdir().unwrap();
    let conn = pandeh_core::db::open(&tmp.path().join("index.db")).unwrap();
    let root = pandeh_core::db::add_root(
        &conn,
        "lib",
        tmp.path().to_str().unwrap(),
        pandeh_core::db::RootRole::Library,
    )
    .unwrap();
    for (id, name) in [(1, "old"), (2, "new")] {
        conn.execute(
            "INSERT INTO galleries(id, root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, ?2, ?3, ?3, ?3, ?3, 1, 0, 0, 0)",
            pandeh_core::rusqlite::params![id, root, name],
        )
        .unwrap();
    }
    let day = 86_400_000i64;
    let now = 100 * day;
    conn.execute(
        "INSERT INTO delete_queue(gallery_id, added_at) VALUES (1, ?1), (2, ?2)",
        [now - 31 * day, now - 5 * day],
    )
    .unwrap();
    assert_eq!(
        pandeh_core::trash::overdue(&conn, 30, now).unwrap(),
        [(1, root)]
    );
    assert_eq!(pandeh_core::trash::overdue(&conn, 3, now).unwrap().len(), 2);
}

#[test]
fn a_publisher_is_kept_under_one_name_whichever_site_named_it() {
    let (_tmp, mut conn, lib) = setup();
    make_gallery(&lib.join("Older"), 1, 3);
    make_gallery(&lib.join("Newer"), 1, 5);
    run(&mut conn);
    let (older, newer) = (id_of(&conn, "Older"), id_of(&conn, "Newer"));
    // chaika's short name, as an older PandEH kept it.
    conn.execute(
        "INSERT INTO tags(namespace, name) VALUES ('publisher', 'irodori')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO gallery_tags(gallery_id, tag_id, source, site) SELECT ?1, id, 0, 'pandachaika' FROM tags WHERE namespace='publisher' AND name='irodori'",
        [older],
    )
    .unwrap();
    // From now on it is kept under the publisher's own name, as HentaiNexus and Koakuma name it.
    tags::add_from_site(&conn, newer, "publisher", "Irodori", "pandachaika").unwrap();
    tags::add_from_site(&conn, newer, "publisher", "Irodori Comics", "schale").unwrap();
    assert_eq!(tags::publisher_name("IRODORI"), "irodori comics");
    // The pass at start moves the older gallery to it, its site kept.
    tags::merge_publisher_names(&conn).unwrap();
    let (n, site, count): (i64, String, i64) = conn
        .query_row(
            "SELECT (SELECT COUNT(*) FROM tags WHERE namespace='publisher' AND name='irodori'),
                    (SELECT gt.site FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE gt.gallery_id=?1 AND t.namespace='publisher' AND t.name='irodori comics'),
                    (SELECT count FROM tags WHERE namespace='publisher' AND name='irodori comics')",
            [older],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((n, site.as_str(), count), (0, "pandachaika", 2));
    let labels: Vec<String> = tags::for_gallery(&conn, newer)
        .unwrap()
        .iter()
        .map(|t| t.label())
        .filter(|l| l.starts_with("publisher:"))
        .collect();
    assert_eq!(labels, ["publisher:irodori comics"]);
}

#[test]
fn preferred_copies_and_grouping_across_languages_and_editions_only_when_asked() {
    let (_tmp, mut conn, lib) = setup();
    make_gallery(&lib.join("[Sample Circle] Garden Walk [English]"), 4, 1);
    make_gallery(&lib.join("[Sample Circle] Garden Walk [Japanese]"), 4, 30);
    make_gallery(
        &lib.join("[Sample Circle] Garden Walk [English] [Decensored]"),
        4,
        60,
    );
    run(&mut conn);
    let (en, ja, dec) = (
        id_of(&conn, "[Sample Circle] Garden Walk [English]"),
        id_of(&conn, "[Sample Circle] Garden Walk [Japanese]"),
        id_of(&conn, "[Sample Circle] Garden Walk [English] [Decensored]"),
    );
    for (id, h) in [
        (en, 0x0F0F_1234_5678_9ABCi64),
        (ja, 0x0F0F_1234_5678_9ABDi64),
        (dec, 0x0F0F_1234_5678_9ABEi64),
    ] {
        conn.execute(
            "INSERT INTO cover_hashes(gallery_id, hash, key) VALUES (?1, ?2, 'x')",
            pandeh_core::rusqlite::params![id, h],
        )
        .unwrap();
    }
    let near = |conn: &pandeh_core::rusqlite::Connection| {
        dupes::find(conn, 6)
            .unwrap()
            .into_iter()
            .filter(|g| !g.exact)
            .map(|g| {
                let mut ids = g.ids;
                ids.sort();
                ids
            })
            .collect::<Vec<_>>()
    };
    let sorted = |mut v: Vec<i64>| {
        v.sort();
        v
    };
    // No rule on: another language and another edition are separate releases.
    assert!(near(&conn).is_empty());
    // Keep English: the Japanese copy is grouped with the English one, and loses to it.
    db::set_setting(&conn, dupes::Prefer::SETTING, "lang=english").unwrap();
    assert_eq!(near(&conn), [sorted(vec![en, ja])]);
    let p = dupes::Prefer::load(&conn);
    let facts = dupes::copy_facts(&conn, &[ja, en]).unwrap();
    assert_eq!(
        dupes::preferred(&facts, &p),
        Some((en, "English".to_string()))
    );
    // And uncensored: the decensored copy joins, and is the one kept.
    db::set_setting(&conn, dupes::Prefer::SETTING, "lang=english;uncen=1").unwrap();
    assert_eq!(near(&conn), [sorted(vec![en, ja, dec])]);
    let p = dupes::Prefer::load(&conn);
    assert_eq!(
        dupes::preferred(&dupes::copy_facts(&conn, &[en, ja, dec]).unwrap(), &p),
        Some((dec, "uncensored".to_string()))
    );
    // Nothing tells two alike copies apart: no choice.
    let mut same = dupes::copy_facts(&conn, &[en]).unwrap();
    same.push(dupes::CopyFacts {
        id: 99,
        ..same[0].clone()
    });
    assert_eq!(dupes::preferred(&same, &p), None);
    assert_eq!(dupes::Prefer::parse(&p.to_setting()), p);
    // One the site tagged "already uploaded", though with more pages: kept until that rule is
    // on, which comes after the others.
    same[1].already_uploaded = true;
    same[1].pages += 1;
    assert_eq!(
        dupes::preferred(&same, &p),
        Some((99, "most pages".to_string()))
    );
    let first = dupes::Prefer {
        first_upload: true,
        ..p
    };
    assert_eq!(
        dupes::preferred(&same, &first),
        Some((en, "not already uploaded".to_string()))
    );
    same[1].editions = vec!["decensored"];
    assert_eq!(
        dupes::preferred(&same, &first),
        Some((99, "uncensored".to_string()))
    );
    assert_eq!(dupes::Prefer::parse(&first.to_setting()), first);
}

#[test]
fn only_an_export_file_is_imported_and_the_trash_is_emptied_on_time() {
    let (_tmp, mut conn, lib) = setup();
    let mut doc = export::export_library(&conn).unwrap();
    assert_eq!(doc["format"], "pandeh-library");
    export::import_library(&mut conn, &doc).unwrap();
    doc["format"] = "something else".into();
    assert!(export::import_library(&mut conn, &doc).is_err());

    let trash = lib.join(trash::TRASH_DIR);
    fs::create_dir_all(trash.join("1000-Long ago")).unwrap();
    fs::create_dir_all(trash.join("99999999999-Just now")).unwrap();
    assert_eq!(trash::purge_trash(&lib), 1);
    assert!(!trash.join("1000-Long ago").exists() && trash.join("99999999999-Just now").exists());
}

/// The date a copy of a gallery shows is its folder's or archive's: packing keeps it.
#[test]
fn packing_and_unpacking_keep_the_dates() {
    use std::time::{Duration, SystemTime};
    let (_tmp, mut conn, lib) = setup();
    make_gallery(&lib.join("Old one"), 3, 5);
    // A winter day in 2014, and pages from two days before; even seconds, as a zip has them.
    let day = SystemTime::UNIX_EPOCH + Duration::from_secs(1_390_000_000);
    let pages = day - Duration::from_secs(2 * 86_400);
    for i in 1..=3 {
        platform::set_modified(&lib.join("Old one").join(format!("00{i}.jpg")), pages).unwrap();
    }
    platform::set_modified(&lib.join("Old one"), day).unwrap();
    run(&mut conn);
    let id = id_of(&conn, "Old one");
    let modified = |p: &Path| fs::metadata(p).unwrap().modified().unwrap();
    let shown = |conn: &Connection| -> i64 {
        conn.query_row("SELECT mtime FROM galleries WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .unwrap()
    };
    let before = shown(&conn);
    assert_eq!(before, 1_390_000_000_000_000_000);

    let rel = pack::pack(&lib, "Old one").unwrap();
    assert_eq!(modified(&lib.join(&rel)), day);
    scan::repacked(&conn, id, &lib, &rel).unwrap();
    assert_eq!(shown(&conn), before);

    let rel = pack::unpack(&lib, &rel).unwrap();
    assert_eq!(modified(&lib.join(&rel)), day);
    assert_eq!(modified(&lib.join(&rel).join("002.jpg")), pages);
    scan::repacked(&conn, id, &lib, &rel).unwrap();
    assert_eq!(shown(&conn), before);
}

/// Without a scan: the row follows the files, and the next scan finds nothing to do.
#[test]
fn a_repacked_gallery_is_the_same_one_at_once() {
    let (_tmp, mut conn, lib) = setup();
    make_gallery(&lib.join("Row"), 3, 5);
    make_gallery(&lib.join("Other"), 2, 50);
    run(&mut conn);
    let id = id_of(&conn, "Row");
    conn.execute("UPDATE galleries SET rating=4 WHERE id=?1", [id])
        .unwrap();
    let rel = pack::pack(&lib, "Row").unwrap();
    // A scan that ran just between has made a row of its own for the archive.
    conn.execute(
        "INSERT INTO galleries(root_id, path, kind, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at)
         SELECT root_id, 'Row.cbz', 1, 'Row.cbz', 'Row', fingerprint, 3, 1, 1, 1 FROM galleries WHERE id=?1",
        [id],
    )
    .unwrap();
    scan::repacked(&conn, id, &lib, &rel).unwrap();
    let g = query::gallery(&conn, id).unwrap().unwrap();
    assert_eq!(
        (g.kind, g.path.as_str(), g.rating, g.missing, g.page_count),
        (scan::KIND_ARCHIVE, "Row.cbz", 4.0, false, 3)
    );
    let r = run(&mut conn);
    assert_eq!((r.added, r.updated, r.moved, r.missing), (0, 0, 0, 0));
    let there: i64 = conn
        .query_row("SELECT COUNT(*) FROM galleries WHERE missing=0", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(there, 2);
}

/// Stopped or ended halfway: what was packed can be undone, the rest is passed over.
#[test]
fn a_run_of_packing_cut_short_can_be_undone() {
    let (_tmp, mut conn, lib) = setup();
    for (i, name) in ["A", "B", "C"].iter().enumerate() {
        make_gallery(&lib.join(name), 3, 10 * (i as u32 + 1));
    }
    run(&mut conn);
    let ids = ["A", "B", "C"].map(|n| id_of(&conn, n));
    let files = serde_json::json!({ "pack": ids.map(|i| (i, "unpack")) });
    let running = history::begin_files(&conn, "Packing 3 galleries", &ids, files).unwrap();
    let entry = history::list(&conn, 1).unwrap()[0].id;
    let rel = pack::pack(&lib, "B").unwrap();
    scan::repacked(&conn, ids[1], &lib, &rel).unwrap();
    let why = history::undo(&mut conn, entry).unwrap_err();
    assert!(format!("{why:#}").contains("still going on"), "{why:#}");
    // As when the program ends here: nobody finishes the entry.
    drop(running);
    history::undo(&mut conn, entry).unwrap();
    for name in ["A", "B", "C"] {
        assert!(lib.join(name).is_dir() && !lib.join(format!("{name}.cbz")).exists());
    }
    assert_eq!(id_of(&conn, "B"), ids[1]);

    // Finished with nothing done: no entry.
    let n = history::list(&conn, 10).unwrap().len();
    let none = serde_json::json!({ "pack": [] });
    history::begin_files(&conn, "Packing", &ids, none.clone())
        .unwrap()
        .finish(&conn, "Packed", &[], none)
        .unwrap();
    assert_eq!(history::list(&conn, 10).unwrap().len(), n);
}

/// The library folder goes away while packing (a share after hibernation) and comes back.
#[test]
fn packing_waits_for_the_drive() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (tmp, _conn, lib) = setup();
    make_gallery(&lib.join("Far"), 3, 5);
    let away = tmp.path().join("away");
    fs::rename(&lib, &away).unwrap();
    let stop = AtomicBool::new(false);
    let said = std::cell::Cell::new(0);
    let back = |_: &str| {
        said.set(said.get() + 1);
        fs::rename(&away, &lib).unwrap();
    };
    let control = pack::Control {
        stop: &stop,
        say: &back,
    };
    let rel = pack::pack_steadily(&lib, "Far", "cbz", &control).unwrap();
    assert!(lib.join(&rel).is_file() && said.get() == 1);

    // Still away when Stop is pressed: it ends, and nothing was touched.
    fs::rename(&lib, &away).unwrap();
    let press = |_: &str| stop.store(true, Ordering::Relaxed);
    let control = pack::Control {
        stop: &stop,
        say: &press,
    };
    let why = pack::unpack_steadily(&lib, &rel, &control).unwrap_err();
    assert!(pack::is_stop(&why), "{why:#}");
    assert!(away.join(&rel).is_file() && !lib.exists());
}

#[test]
fn the_undo_key_takes_back_what_was_done_by_hand_and_the_group_with_it() {
    let (_tmp, mut conn, lib) = setup();
    for (name, seed) in [("A", 10), ("B", 20), ("C", 30)] {
        make_gallery(&lib.join(name), 3, seed);
    }
    run(&mut conn);
    let [a, b, c] = ["A", "B", "C"].map(|n| id_of(&conn, n));
    assert_eq!(history::last_by_hand(&conn).unwrap(), None);
    let group = |ids: &[i64]| dupes::Group {
        ids: ids.to_vec(),
        exact: true,
        score: 0.9,
        reasons: vec!["same cover".into(), "same pages".into()],
    };
    let ids = |conn: &Connection| -> Vec<Vec<i64>> {
        let groups = dupes::saved(conn).unwrap();
        groups.into_iter().map(|g| g.ids).collect()
    };
    dupes::save(&conn, &[group(&[a, b])], None, 5).unwrap();

    // Not duplicates: the group goes, and undoing it brings it back as it was.
    dupes::not_duplicates(&conn, &[a, b]).unwrap();
    assert!(ids(&conn).is_empty());
    let last = history::last_by_hand(&conn).unwrap().unwrap();
    assert!(last.summary.starts_with("Not duplicates"));
    assert_eq!((last.galleries, last.files), (2, false));

    // What PandEH does by itself afterward isn't what the key takes back.
    history::by_itself(&conn, |cn| {
        history::change(cn, "rating", "By itself", &[c], |_| Ok(()))
    })
    .unwrap();
    let done = versions::carry_over(&conn, b, c).unwrap();
    let came = format!("{}: B / C", history::CARRIED_BY_DOWNLOAD);
    let download = history::record_carry(&conn, b, c, &done, false, &came).unwrap();
    assert_eq!(history::last_by_hand(&conn).unwrap(), Some(last.clone()));
    // Both are still ordinary entries of the list.
    history::undo(&mut conn, download).unwrap();

    history::undo(&mut conn, last.id).unwrap();
    assert_eq!(dupes::saved(&conn).unwrap(), [group(&[a, b])]);
    assert!(history::ignored_pairs(&conn).unwrap().is_empty());
    assert_eq!(history::last_by_hand(&conn).unwrap(), None);

    // Found again by a search in the meantime: not listed twice.
    dupes::not_duplicates(&conn, &[a, b]).unwrap();
    let last = history::last_by_hand(&conn).unwrap().unwrap();
    dupes::save(&conn, &[group(&[a, b, c])], None, 6).unwrap();
    history::undo(&mut conn, last.id).unwrap();
    assert_eq!(ids(&conn), [vec![a, b, c]]);

    // One that moved files says so.
    history::record_files(
        &conn,
        "Moved",
        &[a],
        history::capture(&conn, &[a]).unwrap(),
        serde_json::json!({ "move": [] }),
    )
    .unwrap();
    assert!(history::last_by_hand(&conn).unwrap().unwrap().files);
}
