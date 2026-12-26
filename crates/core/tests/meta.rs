//! Metadata import during scans, tag management, collections and history.

use pandeh_core::query::{list_ids, ListSpec, SortKey};
use pandeh_core::rusqlite::Connection;
use pandeh_core::{collections, db, query, scan, tags};
use std::fs;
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

fn setup() -> (tempfile::TempDir, Connection) {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir_all(tmp.path().join("library")).unwrap();
    let conn = db::open(&tmp.path().join("index.db")).unwrap();
    db::add_root(
        &conn,
        "library",
        tmp.path().join("library").to_str().unwrap(),
        db::RootRole::Library,
    )
    .unwrap();
    (tmp, conn)
}

fn labels(conn: &Connection, gid: i64) -> Vec<String> {
    tags::for_gallery(conn, gid)
        .unwrap()
        .iter()
        .map(|t| t.label())
        .collect()
}

fn only_id(conn: &Connection) -> i64 {
    conn.query_row("SELECT id FROM galleries", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn folder_name_import_and_rename_keeps_manual_edits() {
    let (tmp, mut conn) = setup();
    let lib = tmp.path().join("library");
    make_gallery(
        &lib.join("[Blue Circle (Akane)] Summer Night (Star Chronicle) [English]"),
        &[("1.jpg", 11)],
    );
    run(&mut conn);
    let id = only_id(&conn);
    let g = query::gallery(&conn, id).unwrap().unwrap();
    assert_eq!(g.title, "Summer Night");
    assert_eq!(
        g.folder_name,
        "[Blue Circle (Akane)] Summer Night (Star Chronicle) [English]"
    );
    assert_eq!(
        labels(&conn, id),
        [
            "artist:akane",
            "group:blue circle",
            "language:english",
            "parody:star chronicle"
        ]
    );

    // The user removes an imported tag and adds one; a no-change rescan must not undo that.
    let t = tags::for_gallery(&conn, id).unwrap();
    tags::remove(
        &conn,
        id,
        t.iter().find(|t| t.name == "star chronicle").unwrap().id,
    )
    .unwrap();
    tags::add(&conn, id, "female", "big hat", tags::SOURCE_USER).unwrap();
    run(&mut conn);
    assert_eq!(
        labels(&conn, id),
        [
            "artist:akane",
            "female:big hat",
            "group:blue circle",
            "language:english"
        ]
    );

    // Renaming the folder updates the derived title and adds newly derived tags; manual tags stay.
    fs::rename(
        lib.join("[Blue Circle (Akane)] Summer Night (Star Chronicle) [English]"),
        lib.join("[Blue Circle (Akane)] Summer Night Story [Japanese]"),
    )
    .unwrap();
    let r = run(&mut conn);
    assert_eq!(r.moved, 1);
    assert_eq!(
        query::gallery(&conn, id).unwrap().unwrap().title,
        "Summer Night Story"
    );
    assert!(
        labels(&conn, id).contains(&"female:big hat".to_string())
            && labels(&conn, id).contains(&"language:japanese".to_string())
    );

    // A hand-edited title survives renames and a full re-import.
    tags::set_title(&conn, id, "My Title").unwrap();
    fs::rename(
        lib.join("[Blue Circle (Akane)] Summer Night Story [Japanese]"),
        lib.join("[Akane] Other"),
    )
    .unwrap();
    run(&mut conn);
    pandeh_core::meta::reimport_names(&conn).unwrap();
    let g = query::gallery(&conn, id).unwrap().unwrap();
    assert_eq!(
        (g.title.as_str(), g.folder_name.as_str()),
        ("My Title", "[Akane] Other")
    );
    // Re-import replaces imported tags with what the current name says, and keeps the manual one.
    assert_eq!(labels(&conn, id), ["artist:akane", "female:big hat"]);
}

#[test]
fn sidecar_supplies_the_real_title_and_tags() {
    let (tmp, mut conn) = setup();
    let dir = tmp.path().join("library").join("[Akane] Cut off tit");
    make_gallery(&dir, &[("1.jpg", 11), ("2.jpg", 12)]);
    fs::write(
        dir.join("info.json"),
        r#"{"title":"Cut off title, in full","tags":["female:big hat","parody:moon saga"],"url":"https://example.org/g/1/abc/"}"#,
    )
    .unwrap();
    run(&mut conn);
    let id = only_id(&conn);
    let g = query::gallery(&conn, id).unwrap().unwrap();
    // The sidecar is metadata, not a page, and does not change the identity.
    assert_eq!(
        (g.title.as_str(), g.page_count),
        ("Cut off title, in full", 2)
    );
    assert_eq!(
        labels(&conn, id),
        ["artist:akane", "female:big hat", "parody:moon saga"]
    );
    let url: Option<String> = conn
        .query_row("SELECT source_url FROM galleries WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(url.as_deref(), Some("https://example.org/g/1/abc/"));
}

#[test]
fn tag_manager_rename_merge_delete_and_bulk_edit() {
    let (tmp, mut conn) = setup();
    let lib = tmp.path().join("library");
    for (name, size) in [("[akane] One", 1), ("[akane] Two", 2), ("[akan] Three", 3)] {
        make_gallery(&lib.join(name), &[("1.jpg", size)]);
    }
    run(&mut conn);
    let ids: Vec<i64> = list_ids(
        &conn,
        &ListSpec {
            sort: SortKey::Title,
            desc: false,
            ..Default::default()
        },
    )
    .unwrap();
    let find =
        |conn: &Connection, name: &str| tags::browse(conn, Some("artist"), name, 10).unwrap();
    assert_eq!(
        find(&conn, "")
            .iter()
            .map(|t| (t.1.name.clone(), t.1.count))
            .collect::<Vec<_>>(),
        [("akane".to_string(), 2), ("akan".to_string(), 1)]
    );

    // Fix the misspelled tag: renaming onto an existing tag merges the two.
    let typo = find(&conn, "akan")
        .into_iter()
        .find(|t| t.1.name == "akan")
        .unwrap()
        .0;
    tags::rename(&mut conn, typo, "artist", "Akane").unwrap();
    let after = find(&conn, "");
    assert_eq!((after.len(), after[0].1.count), (1, 3));
    // A plain rename keeps every link.
    tags::rename(&mut conn, after[0].0, "artist", "akane sora").unwrap();
    assert_eq!(
        list_ids(
            &conn,
            &ListSpec {
                query: "artist:akane_sora".into(),
                ..Default::default()
            }
        )
        .unwrap()
        .len(),
        3
    );
    assert_eq!(
        tags::namespaces(&conn).unwrap(),
        [("artist".to_string(), 1)]
    );

    tags::add_many(&mut conn, &ids[..2], "", "to read").unwrap();
    assert_eq!(
        list_ids(
            &conn,
            &ListSpec {
                query: r#"tag:"to read""#.into(),
                ..Default::default()
            }
        )
        .unwrap()
        .len(),
        2
    );
    tags::remove_many(&mut conn, &ids, "", "to_read").unwrap();
    assert!(tags::browse(&conn, Some(""), "", 10).unwrap().is_empty());

    let id = find(&conn, "")[0].0;
    tags::delete(&mut conn, id).unwrap();
    assert!(tags::namespaces(&conn).unwrap().is_empty());
    assert!(labels(&conn, ids[0]).is_empty());
}

#[test]
fn collections_keep_a_manual_order() {
    let (tmp, mut conn) = setup();
    let lib = tmp.path().join("library");
    for (name, size) in [("A", 1), ("B", 2), ("C", 3)] {
        make_gallery(&lib.join(name), &[("1.jpg", size)]);
    }
    run(&mut conn);
    let ids: Vec<i64> = list_ids(
        &conn,
        &ListSpec {
            sort: SortKey::Title,
            desc: false,
            ..Default::default()
        },
    )
    .unwrap();
    let (a, b, c) = (ids[0], ids[1], ids[2]);
    let queue = collections::create(&conn, "Queue").unwrap();
    assert_eq!(collections::create(&conn, "Queue").unwrap(), queue);
    collections::add(&conn, queue, &[c, a]).unwrap();
    collections::add(&conn, queue, &[a, b]).unwrap();
    let spec = ListSpec {
        collection: Some(queue),
        sort: SortKey::Collection,
        desc: false,
        ..Default::default()
    };
    assert_eq!(list_ids(&conn, &spec).unwrap(), [c, a, b]);
    collections::shift(&conn, queue, b, -1).unwrap();
    collections::shift(&conn, queue, c, -1).unwrap(); // already first: no change
    assert_eq!(list_ids(&conn, &spec).unwrap(), [c, b, a]);
    assert_eq!(
        list_ids(
            &conn,
            &ListSpec {
                query: "collection:queue -collection:other".into(),
                ..Default::default()
            }
        )
        .unwrap()
        .len(),
        3
    );
    collections::remove(&conn, queue, &[c]).unwrap();
    assert_eq!(
        collections::list(&conn).unwrap(),
        [collections::Collection {
            id: queue,
            name: "Queue".into(),
            count: 2
        }]
    );
    assert_eq!(
        collections::of_gallery(&conn, a).unwrap(),
        [(queue, "Queue".to_string())]
    );
    collections::delete(&conn, queue).unwrap();
    assert!(collections::list(&conn).unwrap().is_empty());
}

#[test]
fn reading_history() {
    let (tmp, mut conn) = setup();
    make_gallery(
        &tmp.path().join("library").join("A"),
        &[("1.jpg", 1), ("2.jpg", 2)],
    );
    run(&mut conn);
    let id = only_id(&conn);
    query::set_progress(&conn, id, 0, false, false, 100).unwrap();
    query::set_progress(&conn, id, 1, true, true, 100).unwrap();
    query::set_progress(&conn, id, 0, false, false, 101).unwrap();
    let g = query::gallery(&conn, id).unwrap().unwrap();
    assert_eq!(
        (
            g.last_page,
            g.finished,
            g.read_count,
            g.last_read_at.is_some()
        ),
        (0, true, 1, true)
    );
    let log: Vec<(i64, i64)> = conn
        .prepare("SELECT day, pages FROM read_log ORDER BY day")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(log, [(100, 2), (101, 1)]);
}

#[test]
fn a_circle_bracket_left_unclosed_still_ends_after_the_artist() {
    use pandeh_core::meta::parse_folder_name;
    let p = parse_folder_name(
        "(C77) [Sample Circle (Sample Artist) Garden Walk [English] {Sample Group}",
    );
    assert_eq!(p.title.as_deref(), Some("Garden Walk"));
    let t: Vec<(String, String)> = p.tags.clone();
    assert!(
        t.contains(&("group".into(), "Sample Circle".into())),
        "{t:?}"
    );
    assert!(
        t.contains(&("artist".into(), "Sample Artist".into())),
        "{t:?}"
    );
    assert!(t.contains(&("language".into(), "english".into())), "{t:?}");
    // With a parody after the title, and no event.
    assert_eq!(
        parse_folder_name(
            "[Sample Circle (Sample Artist) Garden Walk (Sample Series) [English] [Digital]"
        )
        .title
        .as_deref(),
        Some("Garden Walk")
    );
    // Not when something else bracketed comes before the "(…)", or nothing follows it.
    let odd = parse_folder_name("[Sample Artist} Garden Walk (Sample Anthology)");
    assert!(
        !odd.tags
            .iter()
            .any(|(ns, _)| ns == "group" || ns == "artist"),
        "{:?}",
        odd.tags
    );
    let bare = parse_folder_name("[Sample Circle (Sample Artist)");
    assert!(
        !bare.tags.iter().any(|(ns, _)| ns == "group"),
        "{:?}",
        bare.tags
    );
    // Well-formed names read as before.
    assert_eq!(
        parse_folder_name("(C77) [Sample Circle (Sample Artist)] Garden Walk [English]")
            .title
            .as_deref(),
        Some("Garden Walk")
    );
}

#[test]
fn titles_read_whole_from_an_unclosed_circle_bracket_are_read_again() {
    let conn = db::open_in_memory().unwrap();
    let root = db::add_root(&conn, "lib", "x", db::RootRole::Library).unwrap();
    for (name, shown, source) in [
        (
            "[Sample Circle (Sample Artist) Garden Walk [English]",
            "(C77) [Sample Circle (Sample Artist) Garden Walk [English]",
            0,
        ),
        (
            "[Sample Circle (Sample Artist) River Song [English]",
            "[Sample Circle (Sample Artist) River Song [English]",
            1,
        ),
        ("[Another Circle] Quiet Hills", "Quiet Hills", 0),
    ] {
        conn.execute(
            "INSERT INTO galleries(root_id, path, folder_name, display_title, title_source, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, ?2, ?2, ?3, ?4, ?2, 1, 0, 0, 0)",
            pandeh_core::rusqlite::params![root, name, shown, source],
        )
        .unwrap();
    }
    assert_eq!(pandeh_core::meta::fix_unclosed_circles(&conn).unwrap(), 1);
    let titles: Vec<String> = conn
        .prepare("SELECT display_title FROM galleries ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    // The one set by hand stays as it was.
    assert_eq!(
        titles,
        vec![
            "Garden Walk",
            "[Sample Circle (Sample Artist) River Song [English]",
            "Quiet Hills"
        ]
    );
}
