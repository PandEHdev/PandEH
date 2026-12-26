//! Galleries with their pages in them twice (two copies of a download merged).

use pandeh_core::doubles::{self, Keep};
use pandeh_core::rusqlite::Connection;
use pandeh_core::trash::DeleteMode;
use pandeh_core::{db, scan};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn run(conn: &mut Connection) -> scan::ScanReport {
    scan::scan_all(
        conn,
        &scan::ScanOptions::default(),
        &Arc::new(scan::ScanProgress::default()),
    )
    .unwrap()
}

fn id_of(conn: &Connection, folder: &str) -> i64 {
    conn.query_row(
        "SELECT id FROM galleries WHERE folder_name=?1",
        [folder],
        |r| r.get(0),
    )
    .unwrap()
}

/// Pages as (name, byte, size): files of `size` bytes, all `byte`.
fn make(dir: &Path, pages: &[(&str, u8, usize)]) {
    fs::create_dir_all(dir).unwrap();
    for (name, byte, size) in pages {
        fs::write(dir.join(name), vec![*byte; *size]).unwrap();
    }
}

/// A library folder and an index for it.
fn setup() -> (
    tempfile::TempDir,
    PathBuf,
    Connection,
    HashMap<i64, PathBuf>,
) {
    let tmp = tempfile::tempdir().unwrap();
    let lib = tmp.path().join("library");
    let conn = db::open(&tmp.path().join("index.db")).unwrap();
    let root = db::add_root(
        &conn,
        "library",
        lib.to_str().unwrap(),
        db::RootRole::Library,
    )
    .unwrap();
    (tmp, lib.clone(), conn, HashMap::from([(root, lib)]))
}

/// Rescan, compare the candidates' files, and list what is doubled.
fn check(conn: &mut Connection, roots: &HashMap<i64, PathBuf>) -> Vec<doubles::Doubled> {
    run(conn);
    doubles::verify(conn, roots, &mut |_, _, _| true).unwrap();
    doubles::find(conn).unwrap()
}

#[test]
fn a_merged_folder_is_found_and_only_identical_copies_are_removed() {
    let (_tmp, lib, mut conn, roots) = setup();
    // Six pictures, saved once with long names and once with short ones; a seventh and an
    // eighth page are the same size but different pictures.
    let mut pages = Vec::new();
    let long: Vec<String> = (1..=6)
        .map(|i| format!("{i:03} [Circle] A rather long gallery name.jpg"))
        .collect();
    let short: Vec<String> = (1..=6).map(|i| format!("{i:02}.jpg")).collect();
    for i in 0..6 {
        pages.push((long[i].as_str(), i as u8, 100 + i));
        pages.push((short[i].as_str(), i as u8, 100 + i));
    }
    pages.push(("90.jpg", 50, 500));
    pages.push(("91.jpg", 51, 500));
    make(&lib.join("Merged"), &pages);
    // Two blank pages alike in a long gallery are not "doubled".
    let mut normal: Vec<(String, u8, usize)> = (0..20)
        .map(|i| (format!("{i:02}.jpg"), i as u8, 200 + i))
        .collect();
    normal.push(("20.jpg".into(), 5, 205));
    make(
        &lib.join("Normal"),
        &normal
            .iter()
            .map(|(n, b, s)| (n.as_str(), *b, *s))
            .collect::<Vec<_>>(),
    );

    let found = check(&mut conn, &roots);
    assert_eq!(found.len(), 1, "{found:?}");
    let merged = id_of(&conn, "Merged");
    // Only the byte-for-byte copies count: 6, not the 7 pages that share a size.
    assert_eq!(
        (found[0].gallery_id, found[0].pages, found[0].extra),
        (merged, 14, 6)
    );
    let sets = doubles::sets(&conn, merged).unwrap();
    assert_eq!(sets.len(), 6);
    assert!(sets.iter().all(|s| s.len() == 2));

    let r = doubles::remove_copies(
        &conn,
        merged,
        &lib,
        Keep::ShorterNames,
        DeleteMode::Permanent,
    )
    .unwrap();
    assert_eq!(
        r,
        doubles::Removed {
            removed: 6,
            different: 2
        }
    );
    let mut left: Vec<String> = fs::read_dir(lib.join("Merged"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    let mut want: Vec<String> = short.clone();
    want.extend(["90.jpg".to_string(), "91.jpg".to_string()]);
    assert_eq!(left, want);

    // After the rescan it has 8 pages and is no longer listed.
    let report = run(&mut conn);
    assert_eq!(report.changed, vec![merged]);
    assert!(check(&mut conn, &roots).is_empty());
}

#[test]
fn variants_of_one_picture_the_same_size_are_not_doubled() {
    let (_tmp, lib, mut conn, roots) = setup();
    // A CG set: every page the same size, each a different variant (other text, another face).
    make(
        &lib.join("CG set"),
        &(1..=8u8)
            .map(|i| {
                (
                    [
                        "01.png", "02.png", "03.png", "04.png", "05.png", "06.png", "07.png",
                        "08.png",
                    ][i as usize - 1],
                    i,
                    300,
                )
            })
            .collect::<Vec<_>>(),
    );
    assert!(check(&mut conn, &roots).is_empty());
    let cg = id_of(&conn, "CG set");
    assert!(doubles::sets(&conn, cg).unwrap().is_empty());
}

#[test]
fn keeping_longer_names_and_marking_not_doubled() {
    let (_tmp, lib, mut conn, roots) = setup();
    make(
        &lib.join("Twice"),
        &[
            ("1.png", 1, 10),
            ("01 long.png", 1, 10),
            ("2.png", 2, 11),
            ("02 long.png", 2, 11),
        ],
    );
    make(
        &lib.join("Also twice"),
        &[
            ("1.png", 1, 10),
            ("1 copy.png", 1, 10),
            ("2.png", 2, 12),
            ("2 copy.png", 2, 12),
        ],
    );
    assert_eq!(check(&mut conn, &roots).len(), 2);

    let twice = id_of(&conn, "Twice");
    doubles::remove_copies(&conn, twice, &lib, Keep::LongerNames, DeleteMode::Permanent).unwrap();
    assert!(lib.join("Twice/01 long.png").exists() && !lib.join("Twice/1.png").exists());

    // "Not doubled" hides one until its files change.
    let also = id_of(&conn, "Also twice");
    doubles::ignore(&conn, also).unwrap();
    assert!(check(&mut conn, &roots).is_empty());
    make(&lib.join("Also twice"), &[("3.png", 3, 13)]);
    assert_eq!(check(&mut conn, &roots).len(), 1);
}

#[test]
fn an_offline_root_waits() {
    let (_tmp, lib, mut conn, _) = setup();
    make(
        &lib.join("Twice"),
        &[
            ("1.png", 1, 10),
            ("01 long.png", 1, 10),
            ("2.png", 2, 11),
            ("02 long.png", 2, 11),
        ],
    );
    // Listed from the index, but not checked until the folder is back.
    let found = check(&mut conn, &HashMap::new());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].checked, doubles::Checked::Size);
}

#[test]
fn listed_at_once_by_size_then_cleared_or_confirmed_by_content() {
    let (_tmp, lib, mut conn, roots) = setup();
    let big = 100 * 1024;
    // Four pages alike at the start, middle and end, each one byte apart somewhere else:
    // the quick pass keeps them, only the whole-file pass tells them apart.
    let dir = lib.join("Near twins");
    fs::create_dir_all(&dir).unwrap();
    for i in 0..4 {
        let mut bytes = vec![7u8; big];
        bytes[big * (2 + i) / 10] = 8;
        fs::write(dir.join(format!("{i}.png")), bytes).unwrap();
    }
    // Real copies, with long and short names.
    make(
        &lib.join("Merged"),
        &[
            ("1.png", 1, 10),
            ("01 long.png", 1, 10),
            ("2.png", 2, 11),
            ("02 long.png", 2, 11),
        ],
    );
    // Same size, different from the start: the quick pass clears it.
    make(
        &lib.join("Variants"),
        &[
            ("1.png", 1, 10),
            ("2.png", 2, 10),
            ("3.png", 3, 10),
            ("4.png", 4, 10),
        ],
    );
    run(&mut conn);

    // Before any reading, all three are listed from the index, as not checked.
    let found = doubles::find(&conn).unwrap();
    assert_eq!(found.len(), 3);
    assert!(found.iter().all(|d| d.checked == doubles::Checked::Size));

    // Stop after the quick pass: the near twins look like copies so far.
    doubles::verify(&conn, &roots, &mut |stage, _, _| {
        stage == doubles::Stage::Quick
    })
    .unwrap();
    let found = doubles::find(&conn).unwrap();
    let twins = found
        .iter()
        .find(|d| d.title == "Near twins")
        .expect("still listed");
    assert_eq!(twins.checked, doubles::Checked::Quick);
    assert!(
        !found.iter().any(|d| d.title == "Variants"),
        "cleared by the quick pass"
    );

    let mut stages = Vec::new();
    doubles::verify(&conn, &roots, &mut |stage, done, total| {
        stages.push((stage, done, total));
        true
    })
    .unwrap();
    assert_eq!(
        stages.first(),
        Some(&(doubles::Stage::Full, 0, 2)),
        "only the whole-file pass was left: {stages:?}"
    );
    let found = doubles::find(&conn).unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        (found[0].title.as_str(), found[0].checked, found[0].extra),
        ("Merged", doubles::Checked::Full, 2)
    );
}

#[test]
fn keeping_the_oldest_or_newest_copy_and_times_telling_merges_apart() {
    use std::time::{Duration, SystemTime};
    let (_tmp, lib, mut conn, roots) = setup();
    let set_time = |p: &Path, days_ago: u64| {
        let f = fs::File::options().write(true).open(p).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(days_ago * 86_400))
            .unwrap();
    };
    // One naming scheme, but the second half saved a year later: a merge, by time alone.
    let dir = lib.join("Reuploaded");
    make(
        &dir,
        &[
            ("01.png", 1, 10),
            ("02.png", 2, 11),
            ("03.png", 3, 12),
            ("11.png", 1, 10),
            ("12.png", 2, 11),
            ("13.png", 3, 12),
        ],
    );
    for n in ["01", "02", "03"] {
        set_time(&dir.join(format!("{n}.png")), 365);
    }
    // The same, saved together: a set repeating its frames on purpose.
    make(
        &lib.join("CG set"),
        &[
            ("01.png", 1, 10),
            ("02.png", 2, 11),
            ("03.png", 3, 12),
            ("11.png", 1, 10),
            ("12.png", 2, 11),
            ("13.png", 3, 12),
        ],
    );
    let found = check(&mut conn, &roots);
    let merged = |t: &str| found.iter().find(|d| d.title == t).map(|d| d.merged);
    assert_eq!(
        (merged("Reuploaded"), merged("CG set")),
        (Some(true), Some(false))
    );
    let sets = doubles::sets(&conn, id_of(&conn, "Reuploaded")).unwrap();
    assert!(
        sets[0][0].mtime < sets[0][1].mtime,
        "times come with the copies"
    );

    let re = id_of(&conn, "Reuploaded");
    doubles::remove_copies(&conn, re, &lib, Keep::Newest, DeleteMode::Permanent).unwrap();
    let mut left: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, ["11.png", "12.png", "13.png"]);

    let cg = id_of(&conn, "CG set");
    set_time(&lib.join("CG set/11.png"), 30);
    doubles::remove_copies(&conn, cg, &lib, Keep::Oldest, DeleteMode::Permanent).unwrap();
    assert!(lib.join("CG set/11.png").exists() && !lib.join("CG set/01.png").exists());
}

#[test]
fn the_linked_gallerys_page_count_settles_it() {
    let (_tmp, lib, mut conn, roots) = setup();
    // Names that look like two downloads merged, but the site's gallery has every page:
    // the repeats were uploaded that way.
    make(
        &lib.join("As uploaded"),
        &[
            ("1.png", 1, 10),
            ("01 long.png", 1, 10),
            ("2.png", 2, 11),
            ("02 long.png", 2, 11),
        ],
    );
    // One scheme, saved together (a set's own repeats, by names and times), but the site
    // has only half as many pages: two downloads merged.
    make(
        &lib.join("Merged"),
        &[
            ("01.png", 1, 10),
            ("02.png", 2, 11),
            ("11.png", 1, 10),
            ("12.png", 2, 11),
        ],
    );
    run(&mut conn);
    let (up, merged) = (id_of(&conn, "As uploaded"), id_of(&conn, "Merged"));
    for (g, site) in [(up, 4), (merged, 2)] {
        db::add_source(
            &conn,
            g,
            &format!("https://e-hentai.org/g/{g}/abc/"),
            "e-hentai",
        )
        .unwrap();
        pandeh_core::internal::matched(&conn, g, site).unwrap();
    }
    let found = check(&mut conn, &roots);
    let get = |g: i64| found.iter().find(|d| d.gallery_id == g).unwrap().clone();
    assert_eq!((get(up).site_pages, get(up).merged), (4, false));
    assert_eq!((get(merged).site_pages, get(merged).merged), (2, true));
    // Unlinked, the count is forgotten and the names decide again.
    let url = format!("https://e-hentai.org/g/{up}/abc/");
    db::remove_source(&conn, up, &url).unwrap();
    let found = check(&mut conn, &roots);
    let d = found.iter().find(|d| d.gallery_id == up).unwrap();
    assert_eq!((d.site_pages, d.merged), (0, true));
}

#[test]
fn upgrading_fills_in_the_site_page_count_of_galleries_already_linked() {
    let (tmp, lib, mut conn, _) = setup();
    make(&lib.join("Agrees"), &[("1.png", 1, 10), ("2.png", 2, 11)]);
    make(
        &lib.join("Differs"),
        &[("1.png", 1, 10), ("2.png", 2, 11), ("3.png", 3, 12)],
    );
    make(&lib.join("Unlinked"), &[("1.png", 1, 10)]);
    run(&mut conn);
    let (agrees, differs, unlinked) = (
        id_of(&conn, "Agrees"),
        id_of(&conn, "Differs"),
        id_of(&conn, "Unlinked"),
    );
    for g in [agrees, differs] {
        db::add_source(
            &conn,
            g,
            &format!("https://e-hentai.org/g/{g}/abc/"),
            "e-hentai",
        )
        .unwrap();
        conn.execute("UPDATE galleries SET meta_site='e-hentai' WHERE id=?1", [g])
            .unwrap();
    }
    pandeh_core::internal::set(&conn, differs, pandeh_core::internal::PAGE_MISMATCH, true).unwrap();
    // As an index from before the column was there.
    conn.execute_batch("ALTER TABLE galleries DROP COLUMN site_pages; PRAGMA user_version=29;")
        .unwrap();
    drop(conn);
    let conn = db::open(&tmp.path().join("index.db")).unwrap();
    let pages = |g: i64| -> i64 {
        conn.query_row("SELECT site_pages FROM galleries WHERE id=?1", [g], |r| {
            r.get(0)
        })
        .unwrap()
    };
    assert_eq!((pages(agrees), pages(differs), pages(unlinked)), (2, 0, 0));
}

#[test]
fn checking_chosen_galleries_lists_any_copy_and_says_why_not() {
    let (_tmp, lib, mut conn, roots) = setup();
    // 20 pages, one exact copy: too few for the full list.
    let mut pages: Vec<(String, u8, usize)> = (0..20)
        .map(|i| (format!("{i:02}.png"), i as u8, 100 + i))
        .collect();
    pages.push(("20.png".into(), 3, 103));
    make(
        &lib.join("One copy"),
        &pages
            .iter()
            .map(|(n, b, s)| (n.as_str(), *b, *s))
            .collect::<Vec<_>>(),
    );
    make(
        &lib.join("All different"),
        &[("1.png", 1, 10), ("2.png", 2, 11)],
    );
    make(
        &lib.join("Same size only"),
        &[("1.png", 1, 10), ("2.png", 2, 10)],
    );
    assert!(check(&mut conn, &roots).is_empty());
    let (one, diff, size) = (
        id_of(&conn, "One copy"),
        id_of(&conn, "All different"),
        id_of(&conn, "Same size only"),
    );

    let explain = |g: i64| doubles::explain(&conn, g).unwrap().unwrap_or_default();
    assert!(
        explain(one).contains("not been compared yet"),
        "{}",
        explain(one)
    );
    assert_eq!(
        doubles::check_now(&conn, &roots, &[one, diff, size]).unwrap(),
        2,
        "the gallery with no same-size pages needs no reading"
    );
    let found = doubles::find_some(&conn, &[one, diff, size]).unwrap();
    assert_eq!(
        found
            .iter()
            .map(|d| (d.gallery_id, d.extra))
            .collect::<Vec<_>>(),
        [(one, 1)]
    );
    assert!(
        doubles::find(&conn).unwrap().is_empty(),
        "still not on the full list"
    );
    assert!(
        explain(one).contains("needs 3 or a quarter"),
        "{}",
        explain(one)
    );
    assert!(
        explain(diff).contains("None of its 2 pages has the same file size"),
        "{}",
        explain(diff)
    );
    assert!(
        explain(size).contains("none is an exact copy"),
        "{}",
        explain(size)
    );
    doubles::ignore(&conn, one).unwrap();
    assert!(explain(one).contains("marked Not doubled"));
    assert!(doubles::find_some(&conn, &[one]).unwrap().is_empty());
}

/// A picture of `seed`'s own pattern, `w` wide.
fn picture(seed: u32, w: u32) -> image::RgbImage {
    let h = w * 3 / 2;
    image::RgbImage::from_fn(w, h, |x, y| {
        let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
        let v = ((fx * (3.0 + seed as f32 * 1.7)).sin() * (fy * (2.0 + seed as f32)).cos() * 120.0
            + 128.0) as u8;
        image::Rgb([v, 255 - v, (v / 2).wrapping_add(((seed * 40) % 256) as u8)])
    })
}

#[test]
fn re_saved_copies_are_found_by_picture_and_removed_keeping_the_largest() {
    let (tmp, lib, mut conn, roots) = setup();
    let dir = lib.join("Re-saved");
    fs::create_dir_all(&dir).unwrap();
    // Four pictures as PNG, and again as smaller JPEGs under other names (as a site
    // re-encodes): no two files the same size.
    for s in 0..4u32 {
        picture(s, 300)
            .save(dir.join(format!("{:03}.png", s + 1)))
            .unwrap();
        let small = image::imageops::resize(
            &picture(s, 300),
            200,
            300,
            image::imageops::FilterType::Triangle,
        );
        small
            .save(dir.join(format!("{:03} [Circle] Long name.jpg", s + 1)))
            .unwrap();
    }
    run(&mut conn);
    let g = id_of(&conn, "Re-saved");
    assert!(doubles::explain(&conn, g)
        .unwrap()
        .unwrap()
        .contains("None of its 8 pages has the same file size"));

    let thumbs = tmp.path().join("thumbs");
    assert_eq!(
        doubles::check_similar(&conn, &roots, &thumbs, g).unwrap(),
        Some(4)
    );
    let found = doubles::find_some(&conn, &[g]).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].checked, found[0].extra, found[0].merged),
        (doubles::Checked::Similar, 4, true)
    );
    assert!(doubles::explain(&conn, g).unwrap().is_none());
    let sets = doubles::sets(&conn, g).unwrap();
    assert_eq!(sets.len(), 4);
    assert!(sets.iter().all(|s| s.len() == 2));

    doubles::remove_copies(&conn, g, &lib, Keep::Largest, DeleteMode::Permanent).unwrap();
    let mut left: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(
        left,
        ["001.png", "002.png", "003.png", "004.png"],
        "the bigger PNGs stay"
    );
}

#[test]
fn different_pictures_do_not_look_alike() {
    let (tmp, lib, mut conn, roots) = setup();
    let dir = lib.join("Distinct");
    fs::create_dir_all(&dir).unwrap();
    for s in 0..6u32 {
        picture(s * 3 + 1, 240)
            .save(dir.join(format!("{s}.png")))
            .unwrap();
    }
    run(&mut conn);
    let g = id_of(&conn, "Distinct");
    assert_eq!(
        doubles::check_similar(&conn, &roots, &tmp.path().join("thumbs"), g).unwrap(),
        Some(0)
    );
    assert!(doubles::find_some(&conn, &[g]).unwrap().is_empty());
    assert!(doubles::explain(&conn, g)
        .unwrap()
        .unwrap()
        .contains("no two of its 6 pages look alike"));
}

#[test]
fn a_gallery_marked_for_deletion_leaves_the_list() {
    let (_tmp, lib, mut conn, roots) = setup();
    make(
        &lib.join("Twice"),
        &[
            ("1.png", 1, 10),
            ("01 long.png", 1, 10),
            ("2.png", 2, 11),
            ("02 long.png", 2, 11),
        ],
    );
    assert_eq!(check(&mut conn, &roots).len(), 1);
    let g = id_of(&conn, "Twice");
    pandeh_core::trash::queue(&conn, g).unwrap();
    assert!(check(&mut conn, &roots).is_empty());
    assert!(doubles::find_some(&conn, &[g]).unwrap().is_empty());
    assert!(doubles::explain(&conn, g)
        .unwrap()
        .unwrap()
        .contains("marked for deletion"));
    pandeh_core::trash::unqueue(&conn, g).unwrap();
    assert_eq!(check(&mut conn, &roots).len(), 1);
}
