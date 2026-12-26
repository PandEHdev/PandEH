//! The browser companion's marks on listing pages: galleries you have (linked), and
//! those you most likely have (the same title, from another site).

use pandeh_core::db;
use pandeh_core::rusqlite::{params, Connection};
use pandeh_lookup::companion::{marks, Listed, Mark};

fn gallery(conn: &Connection, folder: &str, pages: i64) -> i64 {
    let root = conn
        .query_row("SELECT id FROM roots LIMIT 1", [], |r| r.get(0))
        .unwrap_or_else(|_| db::add_root(conn, "library", "x", db::RootRole::Library).unwrap());
    conn.execute(
        "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at)
         VALUES (?1, ?2, ?2, ?2, ?2, ?3, 0, 0, 0)",
        params![root, folder, pages],
    )
    .unwrap();
    conn.last_insert_rowid()
}

fn listed(url: &str, title: &str, pages: i64) -> Listed {
    Listed {
        url: url.into(),
        title: title.into(),
        pages,
        origin: String::new(),
    }
}

#[test]
fn a_listing_marks_what_you_have_and_what_you_likely_have() {
    let conn = db::open_in_memory().unwrap();
    let linked = gallery(&conn, "[Hoshizora] Sunlit Harbor Days 3 [English]", 71);
    db::add_source(
        &conn,
        linked,
        "https://e-hentai.org/g/3000001/abcdef1234/",
        "e-hentai",
    )
    .unwrap();
    gallery(
        &conn,
        "(C105) [Blue Circle (Akane)] Little Garden (Moon Saga) [English] [Digital]",
        24,
    );
    gallery(&conn, "[Someone] Another Story 2 [English]", 30);

    let got = marks(
        &conn,
        &[
            // Linked: on ExHentai too, as E-Hentai and ExHentai share gallery numbers.
            listed(
                "https://exhentai.org/g/3000001/abcdef1234/",
                "whatever the listing says",
                0,
            ),
            // The same work scraped by Koakuma: no link, but the same title and page count.
            listed(
                "https://koakuma.moe/g/555/0123456789ab",
                "[Blue Circle (Akane)] Little Garden (Moon Saga) [English]",
                24,
            ),
            // The same title without a page count still counts.
            listed("https://hentainexus.com/view/9", "Little Garden", 0),
            // Another volume is not the same gallery.
            listed(
                "https://koakuma.moe/g/556",
                "[Someone] Another Story 3 [English]",
                30,
            ),
            // The same title with far more pages is another gallery.
            listed(
                "https://koakuma.moe/g/557",
                "[Blue Circle (Akane)] Little Garden (Moon Saga) [English]",
                80,
            ),
            listed(
                "https://e-hentai.org/g/42/aaaaaaaaaa/",
                "Nothing like it",
                12,
            ),
            // A panda.chaika.moe archive naming its E-Hentai original: the same, whatever its title.
            Listed {
                origin: "https://e-hentai.org/g/3000001/abcdef1234/".into(),
                ..listed(
                    "https://panda.chaika.moe/archive/7/",
                    "Sunlit Harbor Days (other title)",
                    70,
                )
            },
            // An original that isn't here: back to the title.
            Listed {
                origin: "https://e-hentai.org/g/43/bbbbbbbbbb/".into(),
                ..listed("https://panda.chaika.moe/archive/8/", "Little Garden", 24)
            },
        ],
    )
    .unwrap();
    assert_eq!(
        got[0],
        Mark::Have("[Hoshizora] Sunlit Harbor Days 3 [English]".into())
    );
    let garden =
        "(C105) [Blue Circle (Akane)] Little Garden (Moon Saga) [English] [Digital]".to_string();
    assert_eq!(got[1], Mark::Likely(garden.clone()));
    assert_eq!(got[2], Mark::Likely(garden));
    assert_eq!(got[3], Mark::None);
    assert_eq!(got[4], Mark::None);
    assert_eq!(got[5], Mark::None);
    assert_eq!(
        got[6],
        Mark::Have("[Hoshizora] Sunlit Harbor Days 3 [English]".into())
    );
    assert!(matches!(got[7], Mark::Likely(_)), "{:?}", got[7]);
}

#[test]
fn a_newer_version_of_one_here_is_marked_as_such() {
    let conn = db::open_in_memory().unwrap();
    // Linked to an older version on E-Hentai; the site's newest is another gallery number.
    let old = gallery(&conn, "[Mizuho] Lantern Festival Nights [English]", 20);
    let older_link = "https://e-hentai.org/g/3100001/aaaaaaaaaa/";
    db::add_source(&conn, old, older_link, "e-hentai").unwrap();
    pandeh_core::chain::record(
        &conn,
        old,
        3100001,
        3100001,
        3100777,
        "https://e-hentai.org/g/3100777/bbbbbbbbbb/",
        1,
    )
    .unwrap();
    // Matched on another site that has more pages of it.
    let ongoing = gallery(&conn, "[Kuroba] Morning Bell Diary [English]", 40);
    pandeh_core::internal::set(&conn, ongoing, pandeh_core::internal::NEWER_VERSION, true).unwrap();
    gallery(&conn, "[Kuroba] Evening Bell Diary [English]", 40);

    let got = marks(
        &conn,
        &[
            listed(
                "https://exhentai.org/g/3100777/bbbbbbbbbb/",
                "Lantern Festival Nights (updated)",
                26,
            ),
            listed(older_link, "Lantern Festival Nights", 20),
            listed(
                "https://koakuma.moe/g/901",
                "[Kuroba] Morning Bell Diary [English]",
                58,
            ),
            // The same page count is the copy here, as before.
            listed(
                "https://koakuma.moe/g/902",
                "[Kuroba] Morning Bell Diary [English]",
                40,
            ),
            // More pages than a gallery the site has no newer version of: still another gallery.
            listed(
                "https://koakuma.moe/g/903",
                "[Kuroba] Evening Bell Diary [English]",
                58,
            ),
        ],
    )
    .unwrap();
    assert_eq!(
        got[0],
        Mark::Newer("[Mizuho] Lantern Festival Nights [English]".into())
    );
    assert_eq!(
        got[1],
        Mark::Have("[Mizuho] Lantern Festival Nights [English]".into())
    );
    assert_eq!(
        got[2],
        Mark::Newer("[Kuroba] Morning Bell Diary [English]".into())
    );
    assert_eq!(
        got[3],
        Mark::Likely("[Kuroba] Morning Bell Diary [English]".into())
    );
    assert_eq!(got[4], Mark::None);

    // Updated on E-Hentai since its versions were read here: a later number, more pages (or
    // none shown). The same pages is still Likely.
    let got = marks(
        &conn,
        &[
            listed(
                "https://e-hentai.org/g/3200500/cccccccccc/",
                "[Mizuho] Lantern Festival Nights [English]",
                31,
            ),
            listed(
                "https://e-hentai.org/g/3200501/dddddddddd/",
                "[Mizuho] Lantern Festival Nights [English]",
                0,
            ),
            listed(
                "https://e-hentai.org/g/3200502/eeeeeeeeee/",
                "[Mizuho] Lantern Festival Nights [English]",
                20,
            ),
        ],
    )
    .unwrap();
    let lantern = "[Mizuho] Lantern Festival Nights [English]".to_string();
    assert_eq!(got[0], Mark::Newer(lantern.clone()));
    assert_eq!(got[1], Mark::Newer(lantern.clone()));
    assert_eq!(got[2], Mark::Likely(lantern));

    // Once the newer version is here too, it is simply in the library.
    let new = gallery(
        &conn,
        "[Mizuho] Lantern Festival Nights [English] (updated)",
        26,
    );
    db::add_source(
        &conn,
        new,
        "https://e-hentai.org/g/3100777/bbbbbbbbbb/",
        "e-hentai",
    )
    .unwrap();
    let got = marks(
        &conn,
        &[listed(
            "https://e-hentai.org/g/3100777/bbbbbbbbbb/",
            "x",
            26,
        )],
    )
    .unwrap();
    assert_eq!(
        got[0],
        Mark::Have("[Mizuho] Lantern Festival Nights [English] (updated)".into())
    );
}

#[test]
fn a_short_title_or_another_artist_is_not_likely() {
    let conn = db::open_in_memory().unwrap();
    gallery(
        &conn,
        "[Brightwell] Summer Story completely changes how autumn ends [English]",
        14,
    );
    gallery(&conn, "[Hoshizora] Sunlit Harbor Days 3 [English]", 71);
    // A name cut off by the file system: long enough to be the same title.
    gallery(&conn, "[Somebody] An Extremely Long Title That Goes On and On and On, Well Past Where Any Sensible Title Would Stop", 30);
    let got = marks(
        &conn,
        &[
            // Only the start of a longer title, by someone else.
            listed("https://e-hentai.org/g/1/aaaaaaaaaa/", "[Cloudmere] Summer Story (Original) [AI Generated]", 14),
            // The same title, by another artist.
            listed("https://e-hentai.org/g/2/bbbbbbbbbb/", "[Someone Else] Sunlit Harbor Days 3 [English]", 71),
            // The same artist, part of the name: still the same.
            listed("https://e-hentai.org/g/3/cccccccccc/", "[Kuroneko (Hoshizora)] Sunlit Harbor Days 3 [English]", 71),
            // The listing's title is the whole, the folder cut off.
            listed("https://e-hentai.org/g/4/dddddddddd/", "[Somebody] An Extremely Long Title That Goes On and On and On, Well Past Where Any Sensible Title Would Stop Until the File Name Runs Out of Room [English]", 30),
        ],
    )
    .unwrap();
    assert_eq!(got[0], Mark::None);
    assert_eq!(got[1], Mark::None);
    assert!(matches!(got[2], Mark::Likely(_)), "{:?}", got[2]);
    assert!(matches!(got[3], Mark::Likely(_)), "{:?}", got[3]);
}

/// `PANDEH_MARKS_DB=<a copy of library.db> cargo test --release -p pandeh-lookup --test marks -- --ignored --nocapture`
#[test]
#[ignore]
fn timing_on_a_real_library() {
    let Ok(path) = std::env::var("PANDEH_MARKS_DB") else {
        return;
    };
    let conn = db::open(std::path::Path::new(&path)).unwrap();
    let mut st = conn
        .prepare("SELECT folder_name, page_count FROM galleries ORDER BY random() LIMIT 150")
        .unwrap();
    let mut items: Vec<Listed> = st
        .query_map([], |r| {
            Ok(listed(
                "https://koakuma.moe/g/1",
                &r.get::<_, String>(0)?,
                r.get(1)?,
            ))
        })
        .unwrap()
        .flatten()
        .collect();
    items.extend((0..50).map(|i| {
        listed(
            "https://e-hentai.org/g/1/a/",
            &format!("[Nobody] Unheard Of Title Number {i} [English]"),
            20,
        )
    }));
    let t = std::time::Instant::now();
    let got = marks(&conn, &items).unwrap();
    let likely = got.iter().filter(|m| matches!(m, Mark::Likely(_))).count();
    println!(
        "{} galleries in {:?}: {likely} likely",
        items.len(),
        t.elapsed()
    );
    let t = std::time::Instant::now();
    marks(&conn, &items).unwrap();
    println!("the same 200 again (index kept): {:?}", t.elapsed());
    let t = std::time::Instant::now();
    marks(&conn, &items[..1]).unwrap();
    println!("one gallery (the library read once): {:?}", t.elapsed());
    let t = std::time::Instant::now();
    marks(&conn, &[listed("https://e-hentai.org/g/1/a/", "", 0)]).unwrap();
    println!("one link look-up alone: {:?}", t.elapsed());
}

#[test]
fn the_companions_chaika_requests_count_toward_the_day_and_warn_near_the_limit() {
    use pandeh_lookup::chaika::{CHAIKA, SITE};
    let conn = db::open_in_memory().unwrap();
    let day = 86_400_000;
    assert_eq!(
        pandeh_lookup::count_requests(&conn, SITE, 3, 10 * day).unwrap(),
        3
    );
    assert_eq!(
        pandeh_lookup::count_requests(&conn, SITE, 2, 10 * day + 5).unwrap(),
        5
    );
    // A new day starts from nothing.
    assert_eq!(
        pandeh_lookup::count_requests(&conn, SITE, 1, 11 * day).unwrap(),
        1
    );

    // chaika's own limit (500 a day, on): a warning from 400.
    let pace = pandeh_lookup::saved_pace(&conn, &CHAIKA);
    assert!(pace.cap_on && pace.daily_cap == 500);
    assert!(!pandeh_lookup::near_cap(399, &pace));
    assert!(pandeh_lookup::near_cap(400, &pace));
    // A limit set by hand counts, and none at all never warns.
    db::set_setting(&conn, "lookup_cap:pandachaika", "100").unwrap();
    assert!(pandeh_lookup::near_cap(
        80,
        &pandeh_lookup::saved_pace(&conn, &CHAIKA)
    ));
    db::set_setting(&conn, "lookup_cap_on:pandachaika", "0").unwrap();
    assert!(!pandeh_lookup::near_cap(
        10_000,
        &pandeh_lookup::saved_pace(&conn, &CHAIKA)
    ));
}

/// `PANDEH_MARKS_DB=<copy> PANDEH_MARKS_TITLE=<title> PANDEH_MARKS_PAGES=<n>`: what a listing's title is marked as.
#[test]
#[ignore]
fn probe_a_title() {
    let (Ok(path), Ok(title)) = (
        std::env::var("PANDEH_MARKS_DB"),
        std::env::var("PANDEH_MARKS_TITLE"),
    ) else {
        return;
    };
    let pages = std::env::var("PANDEH_MARKS_PAGES")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(0);
    let conn = db::open(std::path::Path::new(&path)).unwrap();
    println!(
        "{:?}",
        marks(
            &conn,
            &[listed("https://e-hentai.org/g/1/a/", &title, pages)]
        )
        .unwrap()
    );
    println!("words: {:?}", pandeh_lookup::search_words(&title, false));
    let mut st = conn.prepare("SELECT folder_name, COALESCE(site_title,''), COALESCE(site_title_jpn,''), page_count FROM galleries WHERE folder_name LIKE '%' || ?1 || '%'").unwrap();
    // PANDEH_MARKS_LIKE=<part of a folder name>: those galleries' scores against the title.
    let Ok(like) = std::env::var("PANDEH_MARKS_LIKE") else {
        return;
    };
    for r in st
        .query_map([like], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })
        .unwrap()
        .flatten()
    {
        println!(
            "{} pages | {:.3} {:?} | {:.3} {:?} | {:.3}",
            r.3,
            pandeh_lookup::title_score(&r.0, &title),
            r.0,
            pandeh_lookup::title_score(&r.1, &title),
            r.1,
            pandeh_lookup::title_score(&r.2, &title)
        );
    }
}

/// `PANDEH_MARKS_DB=<copy> PANDEH_MARKS_LIST=<file of "title\tpages" lines>`: the likely ones, to read through.
#[test]
#[ignore]
fn probe_a_list() {
    let (Ok(path), Ok(list)) = (
        std::env::var("PANDEH_MARKS_DB"),
        std::env::var("PANDEH_MARKS_LIST"),
    ) else {
        return;
    };
    let conn = db::open(std::path::Path::new(&path)).unwrap();
    let items: Vec<Listed> = std::fs::read_to_string(list)
        .unwrap()
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(t, p)| {
            listed(
                "https://panda.chaika.moe/archive/1/",
                t,
                p.parse().unwrap_or(0),
            )
        })
        .collect();
    let got = marks(&conn, &items).unwrap();
    for (i, m) in items.iter().zip(&got) {
        if let Mark::Likely(f) = m {
            println!("LIKELY {} ({}p)\n    -> {f}", i.title, i.pages);
        }
    }
    println!(
        "{} of {} likely",
        got.iter().filter(|m| matches!(m, Mark::Likely(_))).count(),
        items.len()
    );
}

#[test]
fn a_badge_read_into_a_title_is_taken_off() {
    use pandeh_lookup::companion::without_badge;
    assert_eq!(
        without_badge("Likely[Mizuho] Lantern Festival Nights [English]"),
        "[Mizuho] Lantern Festival Nights [English]"
    );
    assert_eq!(
        without_badge("In library(C105) [Mizuho] Lantern"),
        "(C105) [Mizuho] Lantern"
    );
    assert_eq!(
        without_badge("Newer version[Mizuho] Lantern"),
        "[Mizuho] Lantern"
    );
    // A title that merely starts with the word stays.
    assert_eq!(
        without_badge("Likely Story [English]"),
        "Likely Story [English]"
    );
    assert_eq!(without_badge("[Mizuho] Likely[x]"), "[Mizuho] Likely[x]");
}

#[test]
fn a_gallery_marked_for_deletion_is_not_one_you_have() {
    use pandeh_lookup::companion::{known, listing_marks};
    let conn = db::open_in_memory().unwrap();
    let harbor = gallery(&conn, "[Hoshizora] Sunlit Harbor Days [English]", 40);
    let link = "https://e-hentai.org/g/3000001/abcdef1234/";
    db::add_source(&conn, harbor, link, "e-hentai").unwrap();
    // The site's newest version of it, and what Koakuma keeps from it.
    conn.execute(
        "INSERT INTO gallery_chain(gallery_id, gid, first_gid, current_gid, current_url, checked_at)
         VALUES (?1, 3000001, 3000001, 3000009, 'https://e-hentai.org/g/3000009/abcdef1239/', 0)",
        [harbor],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO koakuma_kept(eh_gid, kept, checked_at) VALUES (3000001, '555', 0)",
        [],
    )
    .unwrap();
    let garden = gallery(&conn, "[Akane] Little Garden Stories [English]", 24);
    let page = [
        listed(link, "[Hoshizora] Sunlit Harbor Days [English]", 40),
        listed(
            "https://e-hentai.org/g/3000009/abcdef1239/",
            "Something else",
            0,
        ),
        listed(
            "https://hentainexus.com/view/77",
            "[Akane] Little Garden Stories [English]",
            24,
        ),
        listed("https://koakuma.moe/g/555", "Something else again", 0),
    ];
    let look = || listing_marks(&conn, &page, 0).unwrap().0;
    let parent = "https://e-hentai.org/g/3000009/abcdef1239/";
    let both = [harbor, garden];
    for id in both {
        pandeh_core::trash::queue(&conn, id).unwrap();
    }
    assert!(look().iter().all(|m| *m == Mark::None), "{:?}", look());
    assert_eq!(known(&conn, link, "").unwrap(), None);
    assert_eq!(known(&conn, parent, link).unwrap(), None);
    // And nothing was linked to it meanwhile.
    assert_eq!(db::sources(&conn, harbor).unwrap().len(), 1);
    // One off the queue and another on it: as many as before, but not the same ones.
    pandeh_core::trash::unqueue(&conn, garden).unwrap();
    assert!(matches!(look()[2], Mark::Likely(_)));
    pandeh_core::trash::queue(&conn, garden).unwrap();
    pandeh_core::trash::unqueue(&conn, harbor).unwrap();
    let got = look();
    assert!(
        matches!(
            got[..],
            [Mark::Have(_), Mark::Newer(_), Mark::None, Mark::Have(_)]
        ),
        "{got:?}"
    );
    assert!(known(&conn, parent, link).unwrap().is_some());
}
