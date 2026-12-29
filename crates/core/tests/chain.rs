//! Version chains: which copy is marked "newer version" and which "newer copy".

use pandeh_core::{chain, db, internal};

fn gallery(conn: &pandeh_core::rusqlite::Connection, root: i64, name: &str) -> i64 {
    conn.execute(
        "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, ?2, ?2, ?2, ?2, 10, 0, 0, 0)",
        pandeh_core::rusqlite::params![root, name],
    )
    .unwrap();
    conn.last_insert_rowid()
}

fn marks(conn: &pandeh_core::rusqlite::Connection, id: i64) -> (bool, bool) {
    (
        internal::has(conn, id, internal::NEWER_VERSION).unwrap(),
        internal::has(conn, id, internal::NEWER_COPY).unwrap(),
    )
}

#[test]
fn copies_of_one_chain_are_marked_by_what_is_newest() {
    let conn = db::open_in_memory().unwrap();
    let root = db::add_root(&conn, "lib", "x", db::RootRole::Library).unwrap();
    let (ch3, ch5, full) = (
        gallery(&conn, root, "[A] Title ch 1-3"),
        gallery(&conn, root, "[A] Title ch 1-5"),
        gallery(&conn, root, "[A] Title"),
    );
    let url = |gid: i64| format!("https://e-hentai.org/g/{gid}/abc/");
    // The site's chain: 100 first, then 200, 300; 400 is the newest, which nobody here has.
    chain::record(&conn, ch3, 100, 100, 400, &url(400), 1).unwrap();
    chain::record(&conn, ch5, 200, 100, 400, &url(400), 1).unwrap();
    chain::record(&conn, full, 300, 100, 400, &url(400), 1).unwrap();
    // The newest copy here is told the site has newer; the older copies that a newer copy is here.
    assert_eq!(marks(&conn, full), (true, false));
    assert_eq!(marks(&conn, ch3), (false, true));
    assert_eq!(marks(&conn, ch5), (false, true));
    let place = chain::place(&conn, ch3).unwrap().unwrap();
    assert_eq!(place.newest_on_site.as_deref(), Some(url(400).as_str()));
    assert_eq!(
        place.copies.iter().map(|c| (c.0, c.2)).collect::<Vec<_>>(),
        [(full, true), (ch5, true)]
    );

    // The newest version downloaded and linked: nothing newer on the site any more.
    let newest = gallery(&conn, root, "[A] Title (newest)");
    chain::record(&conn, newest, 400, 100, 400, &url(400), 2).unwrap();
    assert_eq!(marks(&conn, newest), (false, false));
    assert_eq!(marks(&conn, full), (false, true));
    assert!(chain::place(&conn, full)
        .unwrap()
        .unwrap()
        .newest_on_site
        .is_none());

    // The newest copy deleted from disk: the complete one is the newest here again.
    conn.execute("UPDATE galleries SET missing=1 WHERE id=?1", [newest])
        .unwrap();
    // The complete one's two marks are wrong, and only those are written.
    assert_eq!(chain::recompute_all(&conn).unwrap(), 2);
    assert_eq!(marks(&conn, full), (true, false));
    // All right now: nothing is written at all.
    let before = conn.total_changes();
    assert_eq!(chain::recompute_all(&conn).unwrap(), 0);
    assert_eq!(conn.total_changes(), before);
    // Marks that shouldn't be there go, and those missing come.
    internal::set(&conn, ch3, internal::NEWER_VERSION, true).unwrap();
    internal::set(&conn, ch3, internal::NEWER_COPY, false).unwrap();
    assert_eq!(chain::recompute_all(&conn).unwrap(), 2);
    assert_eq!(marks(&conn, ch3), (false, true));
    // Two copies as the site has them: versions of one gallery, which the newer.
    assert_eq!(
        chain::pair(&conn, ch3, full).unwrap(),
        Some(chain::Pair::BNewer)
    );
    assert_eq!(
        chain::pair(&conn, full, ch5).unwrap(),
        Some(chain::Pair::ANewer)
    );
    let other = gallery(&conn, root, "[B] Another");
    chain::record(&conn, other, 900, 900, 900, &url(900), 1).unwrap();
    assert_eq!(chain::pair(&conn, ch3, other).unwrap(), None);
    let unlinked = gallery(&conn, root, "[A] Title (unlinked)");
    assert_eq!(chain::pair(&conn, ch3, unlinked).unwrap(), None);
    // What the newest copy here replaces: the older copies, not one already queued, nor a
    // pair said not to be versions; another gallery's chain has nothing to replace.
    let mut gone = chain::superseded(&conn).unwrap();
    gone.sort();
    assert_eq!(gone, {
        let mut v = vec![(ch3, full), (ch5, full)];
        v.sort();
        v
    });
    conn.execute(
        "INSERT INTO delete_queue(gallery_id, added_at) VALUES (?1, 0)",
        [ch5],
    )
    .unwrap();
    pandeh_core::dupes::ignore(&conn, &[ch3, full]).unwrap();
    assert!(chain::superseded(&conn).unwrap().is_empty());
    // Unlinked: out of the chain, and its marks go.
    db::add_source(&conn, ch3, &url(100), "e-hentai").unwrap();
    db::remove_source(&conn, ch3, &url(100)).unwrap();
    assert_eq!(marks(&conn, ch3), (false, false));
    assert!(chain::place(&conn, ch3).unwrap().is_none());
}

#[test]
fn the_update_check_takes_unchecked_and_week_old_galleries_first() {
    let conn = db::open_in_memory().unwrap();
    let root = db::add_root(&conn, "lib", "x", db::RootRole::Library).unwrap();
    let ids: Vec<i64> = (0..3)
        .map(|i| gallery(&conn, root, &format!("G{i}")))
        .collect();
    for (i, id) in ids.iter().enumerate() {
        db::add_source(
            &conn,
            *id,
            &format!("https://e-hentai.org/g/{}/abc/", 10 + i),
            "e-hentai",
        )
        .unwrap();
    }
    let week = 7 * 86_400_000;
    let now = 100 * week;
    chain::record(&conn, ids[0], 10, 10, 10, "", now - 2 * week).unwrap(); // checked long ago
    chain::record(&conn, ids[1], 11, 11, 11, "", now - 1000).unwrap(); // checked just now
    let due: Vec<i64> = chain::due(&conn, now - week, 10)
        .unwrap()
        .into_iter()
        .map(|d| d.0)
        .collect();
    // Never checked first, then the stale one; the fresh one waits.
    assert_eq!(due, [ids[2], ids[0]]);
}

#[test]
fn exports_spell_out_the_gallery_number() {
    assert_eq!(
        chain::gallery_ids("https://exhentai.org/g/3341987/c0ffee0001/"),
        Some((3341987, "c0ffee0001".to_string()))
    );
    assert_eq!(chain::gallery_ids("https://example.org/g/1/abc/"), None);
    let conn = db::open_in_memory().unwrap();
    let root = db::add_root(&conn, "lib", "x", db::RootRole::Library).unwrap();
    let id = gallery(&conn, root, "[A] Title");
    db::add_source(
        &conn,
        id,
        "https://e-hentai.org/g/123/abcdef1234/",
        "e-hentai",
    )
    .unwrap();
    chain::record(
        &conn,
        id,
        123,
        100,
        456,
        "https://e-hentai.org/g/456/fff111/",
        1,
    )
    .unwrap();
    let doc = pandeh_core::export::export_library(&conn).unwrap();
    let g = &doc["galleries"][0];
    assert_eq!(
        (
            g["sources"][0]["gid"].as_i64(),
            g["sources"][0]["token"].as_str()
        ),
        (Some(123), Some("abcdef1234"))
    );
    assert_eq!(g["versions"]["newest_gid"].as_i64(), Some(456));
    let (xml, info) = pandeh_core::export::sidecars_for(&conn, id).unwrap();
    let info: serde_json::Value = serde_json::from_str(&info).unwrap();
    assert_eq!(
        (info["gid"].as_i64(), info["versions"]["first_gid"].as_i64()),
        (Some(123), Some(100))
    );
    assert!(xml.contains("<Notes>gid 123, token abcdef1234</Notes>"));
}

#[test]
fn versions_read_from_a_sites_pages_replace_to_the_newest_copy_here() {
    let conn = db::open_in_memory().unwrap();
    let root = db::add_root(&conn, "lib", "x", db::RootRole::Library).unwrap();
    let (v1, v2, v3) = (
        gallery(&conn, root, "[C] Ongoing ch 1"),
        gallery(&conn, root, "[C] Ongoing ch 1-2"),
        gallery(&conn, root, "[C] Ongoing ch 1-3"),
    );
    // Learned page by page: v2's page names v1 as its parent; v2's page lists v3 as newer.
    chain::record_link(&conn, v1, v2, "koakuma", 1).unwrap();
    chain::record_link(&conn, v2, v3, "koakuma", 2).unwrap();
    let mut got = chain::superseded(&conn).unwrap();
    got.sort();
    let mut want = vec![(v1, v3), (v2, v3)];
    want.sort();
    assert_eq!(got, want);
    // The newest gone from disk: the one before it is kept.
    conn.execute("UPDATE galleries SET missing=1 WHERE id=?1", [v3])
        .unwrap();
    assert_eq!(chain::superseded(&conn).unwrap(), [(v1, v2)]);
    // Hidden, either of them: the user settled it, so it is not queued for deletion.
    for id in [v1, v2] {
        pandeh_core::internal::set(&conn, id, pandeh_core::internal::HIDDEN, true).unwrap();
        assert!(chain::superseded(&conn).unwrap().is_empty());
        pandeh_core::internal::set(&conn, id, pandeh_core::internal::HIDDEN, false).unwrap();
    }
    assert_eq!(chain::superseded(&conn).unwrap(), [(v1, v2)]);
    // Updates off for the older one: it isn't replaced by itself.
    chain::set_updates(&conn, v1, false).unwrap();
    assert!(chain::superseded(&conn).unwrap().is_empty());
    chain::set_updates(&conn, v1, true).unwrap();
    assert_eq!(chain::superseded(&conn).unwrap(), [(v1, v2)]);
}

#[test]
fn a_gallery_with_updates_off_is_left_as_it_is() {
    use pandeh_core::internal::{self, NEWER_VERSION};
    let tmp = tempfile::tempdir().unwrap();
    let conn = db::open(&tmp.path().join("index.db")).unwrap();
    let root = db::add_root(
        &conn,
        "Library",
        &tmp.path().to_string_lossy(),
        db::RootRole::Library,
    )
    .unwrap();
    let url = |n: i64| format!("https://exhentai.org/g/{n}/abc{n}/");
    let (a, b, c) = (
        gallery(&conn, root, "[C] Harbor Lights"),
        gallery(&conn, root, "[C] Paper Boats"),
        gallery(&conn, root, "[C] Paper Boats old"),
    );
    chain::record(&conn, a, 10, 10, 90, &url(90), 1).unwrap();
    chain::record(&conn, b, 30, 20, 80, &url(80), 1).unwrap();
    chain::record(&conn, c, 20, 20, 80, &url(80), 1).unwrap();
    let marked = |id: i64| internal::has(&conn, id, NEWER_VERSION).unwrap();
    let waiting = || -> Vec<i64> {
        let list = chain::waiting(&conn).unwrap();
        list.iter().map(|w| w.gallery_id).collect()
    };
    assert!(marked(a) && marked(b));
    assert_eq!(waiting(), [a, b]);
    // Its older copy isn't updated instead.
    chain::set_updates(&conn, b, false).unwrap();
    assert!(!marked(b));
    assert_eq!(waiting(), [a]);
    // The update check finds a newer one still, and the lookup matches it again: no marker,
    // though the details still know the newest.
    chain::record(&conn, b, 30, 20, 95, &url(95), 2).unwrap();
    assert_eq!(chain::recompute_all(&conn).unwrap(), 0);
    internal::matched(&conn, b, 500).unwrap();
    assert!(!marked(b));
    assert_eq!(waiting(), [a]);
    let place = chain::place(&conn, b).unwrap().unwrap();
    assert_eq!(place.newest_on_site, Some(url(95)));
    // On again: as before.
    chain::set_updates(&conn, b, true).unwrap();
    assert!(marked(b));
    assert_eq!(waiting(), [b, a]);
}
