//! Torrents sent from the browser: handed to the torrent client (a watched folder, the
//! feed), and linked once their download is here and complete. Invented torrents only.

use pandeh_core::db;
use pandeh_core::rusqlite::{params, Connection};
use pandeh_lookup::torrents;

fn s(t: &str) -> String {
    format!("{}:{t}", t.len())
}

/// The invented gallery's two files.
fn one() -> Vec<u8> {
    (0..1000u32).map(|i| (i * 7 + 3) as u8).collect()
}
fn two() -> Vec<u8> {
    (0..2500u32).map(|i| (i * 11 + 5) as u8).collect()
}

/// An invented two-file torrent of them (pieces of 2048 bytes), its tracker address
/// carrying an invented personal key.
fn torrent() -> Vec<u8> {
    let all = [one(), two()].concat();
    let hashes: Vec<u8> = all
        .chunks(2048)
        .flat_map(|c| sha1_smol::Sha1::from(c).digest().bytes())
        .collect();
    let files = format!(
        "ld{}i1000e{}l{}eed{}i2500e{}l{}eee",
        s("length"),
        s("path"),
        s("001.jpg"),
        s("length"),
        s("path"),
        s("002.png")
    );
    let mut t = format!(
        "d{}{}{}d{}{files}{}{}{}i2048e6:pieces{}:",
        s("announce"),
        s("http://tracker.invalid/PERSONALKEY123/announce"),
        s("info"),
        s("files"),
        s("name"),
        s("Invented Gallery"),
        s("piece length"),
        hashes.len()
    )
    .into_bytes();
    t.extend_from_slice(&hashes);
    t.extend_from_slice(b"ee");
    t
}

const URL: &str = "https://e-hentai.org/g/91234/decaf00002/";

fn gallery(conn: &Connection, root: i64, path: &str) -> i64 {
    conn.execute(
        "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at)
         VALUES (?1, ?2, ?2, ?2, ?2, 2, 0, 0, 0)",
        params![root, path],
    )
    .unwrap();
    conn.last_insert_rowid()
}

#[test]
fn a_torrent_goes_to_the_client_and_its_download_is_linked_when_complete() {
    let tmp = tempfile::tempdir().unwrap();
    let (watch, feed, inbox) = (
        tmp.path().join("watch"),
        tmp.path().join("feed"),
        tmp.path().join("inbox"),
    );
    std::fs::create_dir_all(&inbox).unwrap();
    let conn = db::open_in_memory().unwrap();
    let root = db::add_root(
        &conn,
        "inbox",
        &inbox.display().to_string(),
        db::RootRole::Inbox,
    )
    .unwrap();
    let now = pandeh_core::now_ms();

    // No way to hand it over chosen: said so.
    assert!(torrents::receive(&conn, &torrent(), URL, None, false, None, None, now).is_err());

    let r = torrents::receive(
        &conn,
        &torrent(),
        URL,
        None,
        true,
        Some(&watch),
        Some(&feed),
        now,
    )
    .unwrap();
    assert_eq!(
        (r.name.as_str(), r.files, r.size, r.have.as_deref()),
        ("Invented Gallery", 2, 3500, None)
    );
    assert_eq!(r.handed, ["the watched folder", "the RSS feed"]);
    // The file, as sent, in the watched folder and the feed's.
    let written: Vec<String> = std::fs::read_dir(&watch)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(written.len(), 1);
    assert!(
        written[0].starts_with("Invented Gallery [") && written[0].ends_with("].torrent"),
        "{written:?}"
    );
    assert_eq!(std::fs::read(watch.join(&written[0])).unwrap(), torrent());
    // Nothing of the tracker's kept.
    let row: String = conn
        .query_row(
            "SELECT info_hash||name||files||gallery_url||sent FROM torrents",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        !row.contains("tracker.invalid") && !row.contains("PERSONALKEY123"),
        "{row}"
    );

    // On the feed, with the key in each address; taking it is noted.
    let waiting = torrents::waiting(&conn, now).unwrap();
    assert_eq!(waiting.len(), 1);
    assert!(waiting[0].outdated);
    let hash = waiting[0].hash.clone();
    let rss = torrents::feed(&conn, &feed, "http://127.0.0.1:8765", "k3y", now).unwrap();
    assert!(
        rss.contains(&format!(
            "http://127.0.0.1:8765/torrents/{hash}.torrent?key=k3y"
        )),
        "{rss}"
    );
    assert!(rss.contains("<title>Invented Gallery</title>"));
    assert_eq!(
        torrents::feed_torrent(&conn, &feed, &hash, now).unwrap(),
        torrent()
    );
    assert!(torrents::feed_torrent(&conn, &feed, "../../secret", now).is_none());
    assert!(torrents::waiting(&conn, now).unwrap()[0].fetched_at > 0);

    // The client is still writing it: not linked.
    let folder = inbox.join("Invented Gallery");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("001.jpg"), one()).unwrap();
    std::fs::write(folder.join("002.png"), &two()[..100]).unwrap();
    let id = gallery(&conn, root, "Invented Gallery");
    // A gallery of the same name elsewhere is not it either.
    let other = gallery(&conn, root, "Elsewhere/Invented Gallery Two");
    assert_eq!(
        torrents::match_downloads(&conn, Some(&feed), now).unwrap(),
        0
    );
    // Every file its full size from the start, a piece still missing: not linked either.
    let mut part = two();
    part[1500..].fill(0);
    std::fs::write(folder.join("002.png"), &part).unwrap();
    assert_eq!(
        torrents::match_downloads(&conn, Some(&feed), now).unwrap(),
        0
    );

    // Complete: linked to the page it was sent from, and off the feed.
    std::fs::write(folder.join("002.png"), two()).unwrap();
    assert_eq!(
        torrents::match_downloads(&conn, Some(&feed), now).unwrap(),
        1
    );
    let links: Vec<String> = {
        let mut st = conn
            .prepare("SELECT url FROM gallery_sources WHERE gallery_id=?1")
            .unwrap();
        st.query_map([id], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    assert_eq!(links, [URL]);
    let none: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM gallery_sources WHERE gallery_id=?1",
            [other],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(none, 0);
    assert!(torrents::waiting(&conn, now).unwrap().is_empty());
    assert!(!feed.join(format!("{hash}.torrent")).exists());

    // Sent again: it is here already, nothing handed over.
    let again = torrents::receive(
        &conn,
        &torrent(),
        URL,
        None,
        false,
        Some(&watch),
        Some(&feed),
        now,
    )
    .unwrap();
    assert_eq!(again.have.as_deref(), Some("Invented Gallery"));
    assert!(again.handed.is_empty());

    // Never downloaded: dropped after KEEP_DAYS, file and all.
    let conn = db::open_in_memory().unwrap();
    torrents::receive(&conn, &torrent(), URL, None, false, None, Some(&feed), now).unwrap();
    let later = now + (torrents::KEEP_DAYS + 1) * 86_400_000;
    torrents::match_downloads(&conn, Some(&feed), later).unwrap();
    assert!(torrents::waiting(&conn, 0).unwrap().is_empty());
    assert!(!feed.join(format!("{hash}.torrent")).exists());
}

#[test]
fn the_update_check_gets_the_header_with_the_port_and_never_the_key() {
    let h = pandeh_lookup::companion::update_header(8765);
    assert!(
        h.contains("// @updateURL    http://127.0.0.1:8765/pandeh.meta.js"),
        "{h}"
    );
    assert!(h.contains(&format!(
        "// @version      {}",
        pandeh_lookup::companion::script_version()
    )));
    assert!(
        !h.contains("__PANDEH") && !h.contains("downloadURL") && !h.contains("key="),
        "{h}"
    );
    assert!(h.trim_end().ends_with("// ==/UserScript=="));
}
