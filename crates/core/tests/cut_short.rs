//! PandEH stopped midway (ended in the Task Manager, a power cut): no gallery is left half
//! there, and what was cut short can be done again.

use pandeh_core::rusqlite::Connection;
use pandeh_core::{db, history, pack, platform, problems, scan, tags, trash};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::{fs, process::Command, time::Duration};

const FILES: usize = 300;

fn jpeg() -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_fn(60, 80, |x, y| image::Rgb([x as u8, y as u8, 9]))
        .write_to(&mut out, image::ImageFormat::Jpeg)
        .unwrap();
    out.into_inner()
}

fn setup(base: &Path, pages: usize) -> (Connection, PathBuf, i64) {
    let lib = base.join("library");
    fs::create_dir_all(lib.join("Big")).unwrap();
    let page = jpeg();
    for i in 0..pages {
        fs::write(lib.join("Big").join(format!("{i:03}.jpg")), &page).unwrap();
    }
    let mut conn = db::open(&base.join("index.db")).unwrap();
    db::add_root(&conn, "l", lib.to_str().unwrap(), db::RootRole::Library).unwrap();
    rescan(&mut conn);
    let id = conn
        .query_row("SELECT id FROM galleries", [], |r| r.get(0))
        .unwrap();
    (conn, lib, id)
}

fn rescan(conn: &mut Connection) {
    let r = scan::scan_all(
        conn,
        &scan::ScanOptions::default(),
        &Arc::new(scan::ScanProgress::default()),
    )
    .unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
}

fn present(conn: &Connection) -> Vec<String> {
    conn.prepare("SELECT path FROM galleries WHERE missing=0 ORDER BY path")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The program that gets killed: this test run by itself in another process (see `killed`).
#[test]
fn child() {
    let Ok(base) = std::env::var("PANDEH_TEST_CHILD") else {
        return;
    };
    let base = PathBuf::from(base);
    let lib = base.join("library");
    fs::write(base.join("started"), b"").unwrap();
    if std::env::var("PANDEH_TEST_WHAT").unwrap() == "delete" {
        let conn = db::open(&base.join("index.db")).unwrap();
        trash::delete_gallery(&conn, 1, &lib, trash::DeleteMode::Permanent).unwrap();
    } else {
        pack::pack(&lib, "Big").unwrap();
    }
}

/// Start the work in a process of its own, and end that process after a moment.
fn killed(base: &Path, what: &str, after: Duration) {
    let _ = fs::remove_file(base.join("started"));
    let mut p = Command::new(std::env::current_exe().unwrap())
        .args(["child", "--exact"])
        .env("PANDEH_TEST_CHILD", base)
        .env("PANDEH_TEST_WHAT", what)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    while !base.join("started").exists() && p.try_wait().unwrap().is_none() {
        std::thread::sleep(Duration::from_millis(1));
    }
    std::thread::sleep(after);
    let _ = p.kill();
    p.wait().unwrap();
}

#[test]
fn a_permanent_delete_that_is_killed_leaves_no_half_gallery() {
    let mut partway = 0;
    for ms in [0, 5, 10, 15, 20, 30, 45, 60] {
        let tmp = tempfile::tempdir().unwrap();
        let (mut conn, lib, _) = setup(tmp.path(), FILES);
        killed(tmp.path(), "delete", Duration::from_millis(ms));
        let left = fs::read_dir(lib.join("Big")).map_or(0, |d| d.count());
        assert!(
            left == 0 || left == FILES,
            "{left} files left after {ms} ms"
        );
        partway += lib.join(trash::TRASH_DIR).exists() as usize;
        // The rest goes at the next start, and the list agrees with the disk.
        trash::purge_trash(&lib);
        let waiting = fs::read_dir(lib.join(trash::TRASH_DIR)).map_or(0, |d| d.count());
        assert_eq!(waiting, 0);
        rescan(&mut conn);
        assert_eq!(present(&conn).len(), usize::from(left > 0), "{ms} ms");
    }
    println!("killed partway: {partway} of 8");
}

#[test]
fn a_pack_that_is_killed_can_be_done_again() {
    for ms in [0, 20, 60, 120, 200, 300] {
        let tmp = tempfile::tempdir().unwrap();
        let (mut conn, lib, _) = setup(tmp.path(), FILES);
        killed(tmp.path(), "pack", Duration::from_millis(ms));
        rescan(&mut conn);
        let found = present(&conn);
        assert!(
            found.iter().all(|p| p == "Big" || p == "Big.cbz") && !found.is_empty(),
            "{found:?} after {ms} ms"
        );
        if found == ["Big"] {
            assert_eq!(fs::read_dir(lib.join("Big")).unwrap().count(), FILES);
            pack::pack(&lib, "Big").unwrap();
        }
        let zip = zip::ZipArchive::new(fs::File::open(lib.join("Big.cbz")).unwrap()).unwrap();
        assert_eq!(zip.len(), FILES);
    }
}

#[test]
fn what_a_stop_leaves_behind_is_no_gallery_and_stops_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut conn, lib, _) = setup(tmp.path(), 3);
    // Half an unpacked folder, half an archive.
    let half = platform::temp_beside(&lib.join("Big.cbz"));
    fs::write(&half, b"PK half").unwrap();
    pack::pack(&lib, "Big").unwrap();
    assert!(!half.exists());
    let half = platform::temp_beside(&lib.join("Big"));
    fs::create_dir(&half).unwrap();
    fs::write(half.join("000.jpg"), jpeg()).unwrap();
    rescan(&mut conn);
    assert_eq!(present(&conn), ["Big.cbz"]);
    pack::unpack(&lib, "Big.cbz").unwrap();
    assert!(!half.exists());
    assert_eq!(fs::read_dir(lib.join("Big")).unwrap().count(), 3);
}

#[test]
fn a_repair_cut_short_after_its_backup_is_carried_on() {
    let tmp = tempfile::tempdir().unwrap();
    let (conn, lib, id) = setup(tmp.path(), 2);
    let page = lib.join("Big").join("000.jpg");
    let backup = lib.join("Big").join("000.jpg.bak");
    let damaged = jpeg()[..900].to_vec();
    fs::write(&page, &damaged).unwrap();
    problems::record(&conn, id, 0, "damaged", "").unwrap();
    let p = problems::get(&conn, id, 0, "damaged").unwrap();
    // Another file's backup is never written over.
    fs::write(&backup, b"something else").unwrap();
    assert!(problems::repair(&conn, &p, &lib).is_err());
    assert_eq!(fs::read(&page).unwrap(), damaged);
    fs::write(&backup, &damaged).unwrap();
    problems::repair(&conn, &p, &lib).unwrap();
    assert_eq!(fs::read(&backup).unwrap(), damaged);
    assert_ne!(fs::read(&page).unwrap(), damaged);
    assert_eq!(fs::read_dir(lib.join("Big")).unwrap().count(), 3);
}

#[test]
fn an_edit_is_in_the_history_before_it_is_made() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut conn, _, id) = setup(tmp.path(), 1);
    let entries = |c: &Connection| -> i64 {
        c.query_row("SELECT COUNT(*) FROM history", [], |r| r.get(0))
            .unwrap()
    };
    let before = entries(&conn);
    history::change(&conn, "rating", "Rated", &[id], |c| {
        assert_eq!(entries(c), before + 1);
        tags::set_rating(c, id, 4.0)
    })
    .unwrap();
    // One that failed leaves no entry.
    let failed: anyhow::Result<()> =
        history::change(&conn, "rating", "Rated", &[id], |_| anyhow::bail!("no"));
    assert!(failed.is_err());
    assert_eq!(entries(&conn), before + 1);
    let entry: i64 = conn
        .query_row("SELECT MAX(id) FROM history", [], |r| r.get(0))
        .unwrap();
    history::undo(&mut conn, entry).unwrap();
    let rating: f64 = conn
        .query_row("SELECT rating FROM galleries WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(rating, 0.0);
}
