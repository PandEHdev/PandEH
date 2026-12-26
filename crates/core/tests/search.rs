//! Search, tags, autocomplete and the randomizer against an in-memory index.

use pandeh_core::query::{list_ids, random_pick, ListSpec, RandomOpts, SortKey};
use pandeh_core::rusqlite::Connection;
use pandeh_core::search::Status;
use pandeh_core::{db, tags};
use std::collections::HashSet;

fn gallery(conn: &Connection, root: i64, title: &str, pages: i64, rating: i64) -> i64 {
    conn.execute(
        "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at, rating)
         VALUES (?1, ?2, ?2, ?2, ?2, ?3, 0, 0, ?3, ?4)",
        pandeh_core::rusqlite::params![root, title, pages, rating],
    )
    .unwrap();
    conn.last_insert_rowid()
}

struct Lib {
    conn: Connection,
    summer: i64,
    winter: i64,
    kanji: i64,
    inbox: i64,
}

fn lib() -> Lib {
    let conn = db::open_in_memory().unwrap();
    let main = db::add_root(&conn, "library", "x", db::RootRole::Library).unwrap();
    let unread = db::add_root(&conn, "inbox", "y", db::RootRole::Inbox).unwrap();
    let summer = gallery(&conn, main, "Summer Night Story", 20, 5);
    let winter = gallery(&conn, main, "Winter Letter Re:Zero", 80, 3);
    let kanji = gallery(&conn, main, "夏の夜の物語", 55, 0);
    let inbox = gallery(&conn, unread, "Summer Garden", 10, 0);
    for (g, tag) in [
        (summer, "artist:Akane"),
        (summer, "language:english"),
        (summer, "female:big_hat"),
        (winter, "artist:haru"),
        (winter, "language:english"),
        (kanji, "artist:akane"),
        (kanji, "language:japanese"),
        (inbox, "artist:akane sora"),
        (inbox, "todo"),
    ] {
        let (ns, name) = tags::split(tag);
        tags::add(&conn, g, &ns, &name, tags::SOURCE_USER).unwrap();
    }
    conn.execute(
        "UPDATE galleries SET favorite=1, last_read_at=5, finished=1 WHERE id=?1",
        [summer],
    )
    .unwrap();
    conn.execute("UPDATE galleries SET last_read_at=5 WHERE id=?1", [winter])
        .unwrap();
    Lib {
        conn,
        summer,
        winter,
        kanji,
        inbox,
    }
}

fn find(l: &Lib, q: &str) -> Vec<i64> {
    let spec = ListSpec {
        query: q.into(),
        sort: SortKey::Added,
        desc: false,
        ..Default::default()
    };
    let mut ids = list_ids(&l.conn, &spec).unwrap();
    ids.sort();
    ids
}

#[test]
fn search_syntax() {
    let l = lib();
    assert_eq!(find(&l, ""), [l.summer, l.winter, l.kanji, l.inbox]);
    assert_eq!(find(&l, "artist:akane"), [l.summer, l.kanji]);
    assert_eq!(find(&l, "ARTIST:Akane language:english"), [l.summer]);
    assert_eq!(find(&l, "artist:akane*"), [l.summer, l.kanji, l.inbox]);
    assert_eq!(find(&l, r#"artist:"akane sora""#), [l.inbox]);
    assert_eq!(find(&l, "artist:akane_sora"), [l.inbox]);
    assert_eq!(find(&l, "language:english -artist:haru"), [l.summer]);
    assert_eq!(find(&l, "female:big_hat"), [l.summer]);
    assert_eq!(find(&l, "tag:todo"), [l.inbox]);
    assert_eq!(find(&l, "tag:english"), [l.summer, l.winter]);
    assert_eq!(find(&l, "pages:>50"), [l.winter, l.kanji]);
    assert_eq!(find(&l, "pages:<=20 rating:>=4"), [l.summer]);
    assert_eq!(find(&l, "-pages:>50"), [l.summer, l.inbox]);
    // Free text: word prefixes through the full-text index, anything else as a substring.
    assert_eq!(find(&l, "summer"), [l.summer, l.inbox]);
    assert_eq!(find(&l, "sum nig"), [l.summer]);
    assert_eq!(find(&l, "summer -garden"), [l.summer]);
    assert_eq!(find(&l, "Re:Zero"), [l.winter]);
    assert_eq!(find(&l, "夜の"), [l.kanji]);
    assert_eq!(find(&l, r#""night story""#), [l.summer]);
    assert_eq!(find(&l, "fav:yes"), [l.summer]);
    assert_eq!(find(&l, "status:finished"), [l.summer]);
    assert_eq!(find(&l, "status:reading"), [l.winter]);
    assert_eq!(find(&l, "status:unread"), [l.kanji, l.inbox]);
    assert_eq!(find(&l, "nothing-like-this"), Vec::<i64>::new());
}

#[test]
fn quick_filters_and_sorting() {
    let l = lib();
    let spec = ListSpec {
        favorites_only: true,
        ..Default::default()
    };
    assert_eq!(list_ids(&l.conn, &spec).unwrap(), [l.summer]);
    let spec = ListSpec {
        status: Some(Status::Unread),
        min_rating: 0,
        ..Default::default()
    };
    assert_eq!(list_ids(&l.conn, &spec).unwrap().len(), 2);
    let spec = ListSpec {
        min_rating: 3,
        sort: SortKey::Rating,
        desc: true,
        ..Default::default()
    };
    assert_eq!(list_ids(&l.conn, &spec).unwrap(), [l.summer, l.winter]);
    let spec = ListSpec {
        sort: SortKey::Pages,
        desc: false,
        ..Default::default()
    };
    assert_eq!(
        list_ids(&l.conn, &spec).unwrap(),
        [l.inbox, l.summer, l.kanji, l.winter]
    );
    let a = list_ids(
        &l.conn,
        &ListSpec {
            sort: SortKey::Random,
            seed: 7,
            ..Default::default()
        },
    )
    .unwrap();
    let b = list_ids(
        &l.conn,
        &ListSpec {
            sort: SortKey::Random,
            seed: 7,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(a, b);
}

#[test]
fn sorts_by_folder_artist_and_circle_and_reads_site_prefixes() {
    let l = lib();
    tags::add(&l.conn, l.winter, "g", "zeta circle", tags::SOURCE_USER).unwrap();
    tags::add(
        &l.conn,
        l.summer,
        "circle",
        "alpha circle",
        tags::SOURCE_USER,
    )
    .unwrap();
    let order = |sort: SortKey, desc: bool| {
        list_ids(
            &l.conn,
            &ListSpec {
                sort,
                desc,
                ..Default::default()
            },
        )
        .unwrap()
    };
    // Artists: akane (summer, kanji), akane sora (inbox), haru (winter).
    assert_eq!(
        order(SortKey::Artist, false),
        [l.summer, l.kanji, l.inbox, l.winter]
    );
    // Galleries without a circle come last in both directions.
    assert_eq!(
        order(SortKey::Group, false),
        [l.summer, l.winter, l.inbox, l.kanji]
    );
    assert_eq!(order(SortKey::Group, true)[..2], [l.winter, l.summer]);
    assert_eq!(
        order(SortKey::Folder, false),
        [l.inbox, l.summer, l.winter, l.kanji]
    );
    // Never-read galleries last, whichever way "last read" is sorted.
    assert_eq!(
        order(SortKey::LastRead, true)[2..]
            .iter()
            .collect::<std::collections::HashSet<_>>(),
        [l.kanji, l.inbox].iter().collect()
    );
    assert_eq!(
        order(SortKey::LastRead, false)[2..]
            .iter()
            .collect::<std::collections::HashSet<_>>(),
        [l.kanji, l.inbox].iter().collect()
    );
    // The site's short prefixes work in searches and when adding tags.
    assert_eq!(find(&l, "g:zeta_circle"), [l.winter]);
    assert_eq!(find(&l, "f:big_hat l:english"), [l.summer]);
    assert_eq!(
        tags::split("f:Big Hat"),
        ("female".to_string(), "big hat".to_string())
    );
    assert_eq!(tags::split("cosplayer:someone").0, "cosplayer");

    // Read state.
    let mut conn = l.conn;
    tags::set_read_state(&mut conn, &[l.summer, l.winter], true).unwrap();
    let unread: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM galleries WHERE finished=0 AND last_read_at IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(unread, 4);
    tags::set_read_state(&mut conn, &[l.kanji], false).unwrap();
    let finished: i64 = conn
        .query_row(
            "SELECT finished FROM galleries WHERE id=?1",
            [l.kanji],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(finished, 1);
}

#[test]
fn tags_counts_and_autocomplete() {
    let l = lib();
    let labels = |input: &str| -> Vec<(String, i64)> {
        tags::suggest(&l.conn, input, 10)
            .unwrap()
            .into_iter()
            .map(|s| (s.label(), s.count))
            .collect()
    };
    assert_eq!(
        labels("ak"),
        [
            ("artist:akane".to_string(), 2),
            ("artist:akane sora".to_string(), 1)
        ]
    );
    assert_eq!(labels("artist:h"), [("artist:haru".to_string(), 1)]);
    // Short forms suggest as search reads them, and tag: is any namespace.
    assert_eq!(labels("a:h"), [("artist:haru".to_string(), 1)]);
    assert_eq!(labels("l:eng")[0], ("language:english".to_string(), 2));
    assert_eq!(labels("tag:har"), [("artist:haru".to_string(), 1)]);
    assert!(labels("tag:").is_empty());
    assert_eq!(labels("lang")[0], ("language:english".to_string(), 2));
    assert!(labels("zzz").is_empty());

    // Adding twice is a no-op; removing updates the count; unused tags stop being suggested.
    tags::add(&l.conn, l.winter, "artist", "Akane", tags::SOURCE_IMPORTED).unwrap();
    tags::add(&l.conn, l.winter, "artist", "akane", tags::SOURCE_USER).unwrap();
    assert_eq!(labels("akane")[0], ("artist:akane".to_string(), 3));
    let t = tags::for_gallery(&l.conn, l.winter).unwrap();
    let akane = t.iter().find(|t| t.name == "akane").unwrap();
    assert_eq!(akane.source, tags::SOURCE_IMPORTED);
    tags::remove(&l.conn, l.winter, akane.id).unwrap();
    assert_eq!(labels("akane")[0].1, 2);
    let haru = t.iter().find(|t| t.name == "haru").unwrap();
    tags::remove(&l.conn, l.winter, haru.id).unwrap();
    assert!(labels("haru").is_empty());

    tags::save_search(&l.conn, "english", "language:english").unwrap();
    tags::save_search(&l.conn, "english", "language:english pages:>10").unwrap();
    let saved = tags::saved_searches(&l.conn).unwrap();
    assert_eq!(
        (saved.len(), saved[0].query.as_str()),
        (1, "language:english pages:>10")
    );
}

#[test]
fn randomizer_respects_filter_options_and_never_repeats() {
    let l = lib();
    let mut rng = fastrand::Rng::with_seed(3);
    let all = ListSpec::default();
    // Shuffle mode: every gallery exactly once, then exhausted.
    let mut drawn = HashSet::new();
    while let Some(id) =
        random_pick(&l.conn, &all, &RandomOpts::default(), &drawn, &mut rng).unwrap()
    {
        assert!(drawn.insert(id));
    }
    assert_eq!(drawn.len(), 4);

    let none = HashSet::new();
    let english = ListSpec {
        query: "language:english".into(),
        ..Default::default()
    };
    for _ in 0..20 {
        let id = random_pick(&l.conn, &english, &RandomOpts::default(), &none, &mut rng)
            .unwrap()
            .unwrap();
        assert!(id == l.summer || id == l.winter);
        let unread = RandomOpts {
            unread_only: true,
            ..Default::default()
        };
        let id = random_pick(&l.conn, &all, &unread, &none, &mut rng)
            .unwrap()
            .unwrap();
        assert!(id == l.kanji || id == l.inbox);
    }
    // Both read galleries were "opened" long ago (timestamp 5 ms), so a recent-days window keeps them.
    let recent = RandomOpts {
        exclude_recent_days: 7,
        ..Default::default()
    };
    l.conn
        .execute(
            "UPDATE galleries SET last_read_at=?1 WHERE id=?2",
            [pandeh_core::now_ms(), l.winter],
        )
        .unwrap();
    for _ in 0..30 {
        assert_ne!(
            random_pick(&l.conn, &all, &recent, &none, &mut rng)
                .unwrap()
                .unwrap(),
            l.winter
        );
    }
    // Rating weight: the 5-star gallery is drawn far more often than the unrated ones.
    let weighted = RandomOpts {
        weight_rating: true,
        ..Default::default()
    };
    let hits = (0..2000)
        .filter(|_| {
            random_pick(&l.conn, &all, &weighted, &none, &mut rng).unwrap() == Some(l.summer)
        })
        .count();
    assert!(hits > 800, "5-star drawn {hits} of 2000");
}

#[test]
fn a_highlight_without_a_namespace_covers_every_namespace() {
    let l = lib();
    let set = pandeh_core::styles::create_tagset(&l.conn, "Default").unwrap();
    pandeh_core::styles::set_style(&l.conn, set, "english", "#FFFFFF", 90, false).unwrap();
    let english: i64 = l
        .conn
        .query_row(
            "SELECT id FROM tags WHERE namespace='language' AND name='english'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let eff = pandeh_core::styles::effective(&l.conn).unwrap();
    assert_eq!(eff.get(&english).map(|e| e.weight), Some(90));
    // A same-named tag that appears later is covered too.
    tags::add(&l.conn, l.kanji, "other", "english", tags::SOURCE_USER).unwrap();
    let later: i64 = l
        .conn
        .query_row(
            "SELECT id FROM tags WHERE namespace='other' AND name='english'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(pandeh_core::styles::effective(&l.conn)
        .unwrap()
        .contains_key(&later));
    // With a namespace, only that tag.
    pandeh_core::styles::set_style(&l.conn, set, "artist:haru", "", 50, false).unwrap();
    assert_eq!(
        pandeh_core::styles::styles(&l.conn, set)
            .unwrap()
            .iter()
            .filter(|s| s.name == "haru")
            .count(),
        1
    );
    // What it covers right now, most used first; tags no gallery carries are left out.
    let covered = pandeh_core::styles::covered_by(&l.conn, "english").unwrap();
    assert_eq!(
        covered.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(),
        ["language:english", "other:english"]
    );
    assert!(covered[0].1 >= covered[1].1);
    // The bare entry is stored once: no copies per namespace to clutter the list or come back after deleting.
    assert_eq!(
        pandeh_core::styles::styles(&l.conn, set)
            .unwrap()
            .iter()
            .filter(|s| s.name == "english")
            .count(),
        1
    );
    // Changing it changes every namespace.
    pandeh_core::styles::set_style(&l.conn, set, "english", "#FF0000", 20, false).unwrap();
    let eff = pandeh_core::styles::effective(&l.conn).unwrap();
    assert_eq!(
        eff.get(&english).map(|e| (e.color, e.weight)),
        Some((Some([255, 0, 0]), 20))
    );
    // An exact entry wins over the bare one in the same tagset.
    pandeh_core::styles::set_style(&l.conn, set, "language:english", "#00FF00", 70, false).unwrap();
    assert_eq!(
        pandeh_core::styles::effective(&l.conn)
            .unwrap()
            .get(&english)
            .map(|e| e.weight),
        Some(70)
    );
    // Deleting an entry sticks.
    pandeh_core::styles::delete_style(&l.conn, set, english).unwrap();
    let left: Vec<String> = pandeh_core::styles::styles(&l.conn, set)
        .unwrap()
        .iter()
        .map(|s| s.label())
        .collect();
    assert!(!left.contains(&"language:english".to_string()), "{left:?}");
    // Hiding through a bare entry hides galleries carrying the name in any namespace.
    pandeh_core::styles::set_style(&l.conn, set, "english", "", 20, true).unwrap();
    let shown = list_ids(&l.conn, &ListSpec::default()).unwrap();
    assert!(!shown.contains(&l.kanji), "kanji carries other:english");
}

#[test]
fn filters_by_folder() {
    let l = lib();
    l.conn
        .execute(
            "UPDATE galleries SET path='Unread/New/' || path WHERE id=?1",
            [l.kanji],
        )
        .unwrap();
    assert_eq!(find(&l, "folder:inbox"), [l.inbox]);
    assert_eq!(find(&l, "folder:library"), [l.summer, l.winter, l.kanji]);
    assert_eq!(find(&l, "folder:unread"), [l.kanji]);
    assert_eq!(find(&l, "folder:new"), [l.kanji]);
    assert_eq!(
        find(&l, "-folder:unread -folder:inbox"),
        [l.summer, l.winter]
    );
    let root: i64 = l
        .conn
        .query_row("SELECT id FROM roots WHERE name='inbox'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        list_ids(
            &l.conn,
            &ListSpec {
                root: Some(root),
                ..Default::default()
            }
        )
        .unwrap(),
        [l.inbox]
    );
}

#[test]
fn imported_tagsets_replace_their_namesakes_and_keep_negative_weights() {
    use pandeh_core::styles::{self, ImportedSet, ImportedTag};
    let mut l = lib();
    let tag = |t: &str, w: i64, hidden: bool, watched: bool| ImportedTag {
        tag: t.into(),
        color: String::new(),
        weight: w,
        hidden,
        watched,
    };
    let first = ImportedSet {
        name: "Tagset #1".into(),
        enabled: true,
        color: String::new(),
        tags: vec![
            tag("language:english", 99, false, true),
            tag("female:glasses", -20, false, false),
        ],
    };
    assert_eq!(styles::import_sets(&mut l.conn, &[first]).unwrap(), 2);
    // Imported again with one tag gone: the tagset mirrors the site, not the union.
    let again = ImportedSet {
        name: "Tagset #1".into(),
        enabled: false,
        color: "#ABCDEF".into(),
        tags: vec![tag("female:glasses", -20, false, false)],
    };
    styles::import_sets(&mut l.conn, &[again]).unwrap();
    let sets = styles::tagsets(&l.conn).unwrap();
    let set = sets.iter().find(|s| s.name == "Tagset #1").unwrap();
    assert_eq!(
        (set.enabled, set.color.as_str(), set.count),
        (false, "#ABCDEF", 1)
    );
    let s = &styles::styles(&l.conn, set.id).unwrap()[0];
    assert_eq!((s.label(), s.weight), ("female:glasses".to_string(), -20));
    // Out of range weights are held to -99 to 100 (the site's 99, and 100 for categories).
    styles::set_style(&l.conn, set.id, "male:beard", "", 150, false).unwrap();
    assert!(styles::styles(&l.conn, set.id)
        .unwrap()
        .iter()
        .any(|s| s.name == "beard" && s.weight == 100));
}

#[test]
fn galleries_without_a_category_are_found_as_uncategorized() {
    let l = lib();
    for (g, cat) in [(l.summer, "Doujinshi"), (l.winter, "Non-H")] {
        tags::add(
            &l.conn,
            g,
            "category",
            &tags::normalize(cat),
            tags::SOURCE_USER,
        )
        .unwrap();
    }
    let mut none = vec![l.kanji, l.inbox];
    none.sort();
    assert_eq!(find(&l, "category:uncategorized"), none);
    assert_eq!(find(&l, "category:uncat*"), none);
    assert_eq!(find(&l, "category:doujinshi"), vec![l.summer]);
    let mut some = vec![l.summer, l.winter];
    some.sort();
    assert_eq!(find(&l, "-category:uncategorized"), some);
    // Other namespaces, and "has any category", are untouched.
    assert!(find(&l, "uncategorized").is_empty());
    let s = tags::suggest(&l.conn, "category:unc", 10).unwrap();
    assert_eq!((s[0].name.as_str(), s[0].count), ("uncategorized", 2));
    // Offered from the first letter, written out or with the short form.
    for typed in ["category:u", "cat:u", "cat:uncat"] {
        let s = tags::suggest(&l.conn, typed, 10).unwrap();
        assert_eq!(
            s.first().map(|s| s.name.as_str()),
            Some("uncategorized"),
            "{typed}"
        );
    }
    // Nothing typed after it: every category, with uncategorized after them, even when
    // all ten of E-Hentai's are in use (more than the usual ten suggestions).
    for (i, cat) in styles_list().iter().enumerate() {
        let g = [l.summer, l.winter][i % 2];
        tags::add(&l.conn, g, "category", cat, tags::SOURCE_USER).unwrap();
    }
    let s = tags::suggest(&l.conn, "cat:", 10).unwrap();
    assert_eq!(s.len(), 11, "{s:?}");
    assert_eq!(s.last().map(|s| s.name.as_str()), Some("uncategorized"));

    // "Add categories" puts every category in a tagset in its usual colour, once.
    use pandeh_core::styles;
    let set = styles::create_tagset(&l.conn, "Mine").unwrap();
    styles::set_style(&l.conn, set, "category:manga", "#123456", 5, false).unwrap();
    let added = styles::add_categories(&l.conn, set).unwrap();
    assert_eq!(
        added,
        styles::CATEGORIES.len() - 1,
        "manga was already there"
    );
    assert_eq!(styles::add_categories(&l.conn, set).unwrap(), 0);
    let list = styles::styles(&l.conn, set).unwrap();
    let color = |n: &str| {
        list.iter()
            .find(|s| s.namespace == "category" && s.name == n)
            .map(|s| s.color.clone())
            .unwrap()
    };
    assert_eq!(color("manga"), "#123456", "a category's own colour is kept");
    assert_eq!(
        color("doujinshi"),
        styles::format_color(styles::category_color("doujinshi"))
    );
    assert_eq!(
        color("non-h"),
        styles::format_color(styles::category_color("non-h"))
    );
    let id = styles::uncategorized_id(&l.conn).unwrap();
    assert!(styles::effective(&l.conn).unwrap().contains_key(&id));
    let weight = |n: &str| {
        list.iter()
            .find(|s| s.namespace == "category" && s.name == n)
            .map(|s| s.weight)
            .unwrap()
    };
    assert_eq!(
        (weight("manga"), weight("doujinshi")),
        (5, styles::CATEGORY_WEIGHT),
        "added ones come first; a set number is kept"
    );
}

#[test]
fn the_default_tagset_lists_categories_first_even_after_an_import() {
    use pandeh_core::styles::{self, ImportedSet, ImportedTag};
    let mut l = lib();
    let default = styles::tagsets(&l.conn)
        .unwrap()
        .into_iter()
        .find(|s| s.name == "Default")
        .unwrap()
        .id;
    let weights = |c: &rusqlite::Connection| -> Vec<(String, i64)> {
        styles::styles(c, default)
            .unwrap()
            .into_iter()
            .map(|s| (s.label(), s.weight))
            .collect()
    };
    let have = weights(&l.conn);
    assert_eq!(have.len(), styles::CATEGORIES.len(), "{have:?}");
    assert!(
        have.iter()
            .all(|(t, w)| t.starts_with("category:") && *w == styles::CATEGORY_WEIGHT),
        "{have:?}"
    );
    // Changed by hand, then the site's Default tagset imported over it: the categories stay
    // as they were set, beside the imported tags.
    styles::set_style(&l.conn, default, "category:manga", "", 40, false).unwrap();
    let site = ImportedSet {
        name: "Default".into(),
        enabled: true,
        color: String::new(),
        tags: vec![ImportedTag {
            tag: "female:glasses".into(),
            color: String::new(),
            weight: 99,
            hidden: false,
            watched: false,
        }],
    };
    styles::import_sets(&mut l.conn, &[site]).unwrap();
    let after = weights(&l.conn);
    assert_eq!(after.len(), styles::CATEGORIES.len() + 1, "{after:?}");
    assert!(
        after.contains(&("category:manga".into(), 40))
            && after.contains(&("category:doujinshi".into(), styles::CATEGORY_WEIGHT))
    );
    assert!(after.contains(&("female:glasses".into(), 99)));
}

#[test]
fn source_finds_galleries_by_the_site_their_links_point_to() {
    let l = lib();
    db::add_source(
        &l.conn,
        l.summer,
        "https://exhentai.org/g/1/abc/",
        "exhentai",
    )
    .unwrap();
    db::add_source(
        &l.conn,
        l.winter,
        "https://e-hentai.org/g/2/def/",
        "e-hentai",
    )
    .unwrap();
    // A second link on another site counts too, not only the main one.
    db::add_source(&l.conn, l.winter, "https://koakuma.moe/g/3", "schale").unwrap();
    db::add_source(
        &l.conn,
        l.kanji,
        "https://hentainexus.com/view/4",
        "hentainexus",
    )
    .unwrap();
    assert_eq!(find(&l, "source:exhentai"), vec![l.summer]);
    assert_eq!(find(&l, "source:e-hentai"), vec![l.winter]);
    assert_eq!(find(&l, "source:koakuma"), vec![l.winter]);
    // Its name before still works, as in a saved search.
    assert_eq!(find(&l, "source:schale"), vec![l.winter]);
    assert_eq!(find(&l, "source:hentainexus"), vec![l.kanji]);
    assert!(find(&l, "source:chaika").is_empty());
    // Any other word is looked for in the address.
    assert_eq!(find(&l, "source:hentainexus.com/view"), vec![l.kanji]);
    let mut not_ex = vec![l.winter, l.kanji, l.inbox];
    not_ex.sort();
    assert_eq!(find(&l, "-source:exhentai"), not_ex);

    let s = pandeh_core::search::suggest_sources(&l.conn, "source:e");
    let got: Vec<_> = s.iter().map(|s| (s.label(), s.count)).collect();
    assert_eq!(
        got,
        [
            ("source:exhentai".to_string(), 1),
            ("source:e-hentai".to_string(), 1)
        ]
    );
    assert_eq!(
        pandeh_core::search::suggest_sources(&l.conn, "source:").len(),
        5
    );
    assert!(pandeh_core::search::suggest_sources(&l.conn, "artist:e").is_empty());
}

#[test]
fn patterns_between_slashes_search_titles_and_tag_names() {
    let l = lib();
    // Titles, in any case.
    assert_eq!(
        find(&l, "/^summer (night|garden)/"),
        sorted(vec![l.summer, l.inbox])
    );
    assert_eq!(find(&l, "/^SUMMER GARDEN$/"), vec![l.inbox]);
    assert_eq!(find(&l, "-/^summer/"), sorted(vec![l.winter, l.kanji]));
    assert_eq!(find(&l, "/夜の物/"), vec![l.kanji]);
    // Tag names, in a namespace or any.
    assert_eq!(
        find(&l, "artist:/^akane$/"),
        sorted(vec![l.summer, l.kanji])
    );
    assert_eq!(
        find(&l, "a:/^akane( sora)?$/"),
        sorted(vec![l.summer, l.kanji, l.inbox])
    );
    assert_eq!(
        find(&l, "tag:/^(todo|haru)$/"),
        sorted(vec![l.winter, l.inbox])
    );
    // With other terms.
    assert_eq!(find(&l, "artist:/^akane/ l:english"), vec![l.summer]);
}

/// E-Hentai's ten categories (without "uncategorized").
fn styles_list() -> Vec<&'static str> {
    pandeh_core::styles::CATEGORIES
        .iter()
        .copied()
        .filter(|c| *c != pandeh_core::styles::UNCATEGORIZED)
        .collect()
}

fn sorted(mut v: Vec<i64>) -> Vec<i64> {
    v.sort();
    v
}

#[test]
fn a_name_in_several_namespaces_is_also_offered_for_any_namespace() {
    let l = lib();
    tags::add(&l.conn, l.summer, "female", "glasses", tags::SOURCE_USER).unwrap();
    tags::add(&l.conn, l.winter, "male", "glasses", tags::SOURCE_USER).unwrap();
    tags::add(&l.conn, l.kanji, "", "glasses", tags::SOURCE_USER).unwrap();
    // The same gallery under two namespaces counts once.
    tags::add(&l.conn, l.summer, "male", "glasses", tags::SOURCE_USER).unwrap();
    tags::add(&l.conn, l.inbox, "female", "glasgow", tags::SOURCE_USER).unwrap();
    let got = |input: &str| -> Vec<(String, i64)> {
        tags::suggest_for_search(&l.conn, input, 10)
            .unwrap()
            .into_iter()
            .map(|s| (s.label(), s.count))
            .collect()
    };
    let s = got("glass");
    assert_eq!(s[0], ("glasses".to_string(), 3), "{s:?}");
    assert!(
        s.iter().any(|x| x.0 == "female:glasses") && s.iter().any(|x| x.0 == "male:glasses"),
        "{s:?}"
    );
    assert_eq!(s.iter().filter(|x| x.0 == "glasses").count(), 1);
    // A name in one namespace only needs no extra entry.
    assert!(!got("glasg").iter().any(|x| x.0 == "glasgow"));
    assert_eq!(got("tag:glass")[0], ("glasses".to_string(), 3));
    // A namespace typed means that namespace, short forms too.
    assert!(got("f:glass").iter().all(|x| x.0.starts_with("female:")));
    assert!(got("f:gla").iter().any(|x| x.0 == "female:glasses"));
    assert_eq!(pandeh_core::tags::expand_namespace("cat"), "category");
    // What the any-namespace entry searches for finds all three.
    let mut all = vec![l.summer, l.winter, l.kanji];
    all.sort();
    assert_eq!(find(&l, "tag:glasses"), all);
}

#[test]
fn plain_site_tags_give_way_to_namespaced_ones_and_tags_can_be_cleared() {
    let l = lib();
    let g = l.summer;
    tags::add_from_site(&l.conn, g, "female", "glasses", "schale").unwrap();
    // The same name without a namespace: left out.
    tags::add_from_site(&l.conn, g, "", "glasses", "hentainexus").unwrap();
    // A plain one first, then its namespaced form: the plain one goes.
    tags::add_from_site(&l.conn, g, "", "stockings", "hentainexus").unwrap();
    tags::add_from_site(&l.conn, g, "female", "stockings", "schale").unwrap();
    tags::add(&l.conn, g, "", "my own", tags::SOURCE_USER).unwrap();
    pandeh_core::internal::set(&l.conn, g, pandeh_core::internal::REVIEWED, true).unwrap();
    let labels = |l: &Lib| -> Vec<String> {
        tags::for_gallery(&l.conn, g)
            .unwrap()
            .iter()
            .map(|t| t.label())
            .collect()
    };
    let have = labels(&l);
    assert!(
        have.contains(&"female:glasses".to_string()) && !have.contains(&"glasses".to_string()),
        "{have:?}"
    );
    assert!(
        have.contains(&"female:stockings".to_string()) && !have.contains(&"stockings".to_string()),
        "{have:?}"
    );
    // The site's tags go; yours and the program's stay.
    tags::clear(&l.conn, g, false).unwrap();
    let have = labels(&l);
    assert!(
        have.contains(&"my own".to_string()) && have.contains(&"internal:reviewed".to_string()),
        "{have:?}"
    );
    assert!(
        !have.contains(&"female:glasses".to_string())
            && !have.contains(&"female:stockings".to_string()),
        "{have:?}"
    );
    // All: yours too, never the program's.
    tags::clear(&l.conn, g, true).unwrap();
    assert_eq!(labels(&l), ["internal:reviewed"]);
}

#[test]
fn finds_your_comments() {
    let l = lib();
    pandeh_core::query::set_comment(
        &l.conn,
        l.summer,
        "  Reread the beach chapter, 100% worth it ",
    )
    .unwrap();
    pandeh_core::query::set_comment(&l.conn, l.winter, "boring").unwrap();
    // Anywhere in the comment, any case; quoted for several words; % taken as itself.
    assert_eq!(find(&l, "comment:beach"), vec![l.summer]);
    assert_eq!(find(&l, "comment:BORING"), vec![l.winter]);
    assert_eq!(find(&l, "comment:\"beach chapter\""), vec![l.summer]);
    assert_eq!(find(&l, "comment:100%"), vec![l.summer]);
    assert!(find(&l, "comment:1%0").is_empty());
    assert_eq!(
        find(&l, "-comment:boring"),
        vec![l.summer, l.kanji, l.inbox]
    );
    assert_eq!(find(&l, "has:comment"), vec![l.summer, l.winter]);
    assert_eq!(find(&l, "-has:comment"), vec![l.kanji, l.inbox]);
    // Kept trimmed; removing it is setting it empty.
    let c: String = l
        .conn
        .query_row(
            "SELECT user_comment FROM galleries WHERE id=?1",
            [l.summer],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(c, "Reread the beach chapter, 100% worth it");
    pandeh_core::query::set_comment(&l.conn, l.winter, "").unwrap();
    assert_eq!(find(&l, "has:comment"), vec![l.summer]);
}

#[test]
fn ratings_yours_the_sites_and_either() {
    let l = lib();
    // lib(): summer 5 stars, winter 3, kanji and inbox unrated. Half stars now, and site averages.
    tags::set_rating(&l.conn, l.winter, 3.5).unwrap();
    tags::set_rating(&l.conn, l.kanji, 2.3).unwrap(); // to the nearest half: 2.5
    for (id, avg) in [(l.summer, 4.1), (l.winter, 4.8), (l.inbox, 4.6)] {
        l.conn
            .execute(
                "UPDATE galleries SET site_rating=?2 WHERE id=?1",
                pandeh_core::rusqlite::params![id, avg],
            )
            .unwrap();
    }
    let r: f64 = l
        .conn
        .query_row("SELECT rating FROM galleries WHERE id=?1", [l.kanji], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(r, 2.5);
    // urating: yours only; srating: the site's only.
    assert_eq!(find(&l, "urating:>=3.5"), vec![l.summer, l.winter]);
    assert_eq!(find(&l, "urating:3.5"), vec![l.winter]);
    assert_eq!(find(&l, "srating:>4.5"), vec![l.winter, l.inbox]);
    // rating: yours when you gave one, else the site's (inbox has only the site's 4.6).
    assert_eq!(find(&l, "rating:>=4.5"), vec![l.summer, l.inbox]);
    assert_eq!(find(&l, "rating:<3"), vec![l.kanji]);
    assert!(find(&l, "rating:>9").is_empty());
    // Sorted by it: yours, else the site's, highest first.
    let spec = ListSpec {
        sort: SortKey::Rating,
        desc: true,
        ..Default::default()
    };
    assert_eq!(
        list_ids(&l.conn, &spec).unwrap(),
        vec![l.summer, l.inbox, l.winter, l.kanji]
    );
    assert_eq!(tags::rating_text(3.5), "3.5");
    assert_eq!(tags::rating_text(4.0), "4");
}

#[test]
fn sizes_yours_and_the_sites() {
    let l = lib();
    let mib = 1_048_576i64;
    for (id, mine, site) in [
        (l.summer, 40 * mib, 41 * mib),
        (l.winter, 20 * mib, 50 * mib),
        (l.kanji, 5 * mib, 0),
    ] {
        l.conn
            .execute(
                "UPDATE galleries SET size_bytes=?2, site_size=?3 WHERE id=?1",
                pandeh_core::rusqlite::params![id, mine, site],
            )
            .unwrap();
    }
    l.conn
        .execute(
            "UPDATE galleries SET size_bytes=?2 WHERE id=?1",
            pandeh_core::rusqlite::params![l.inbox, 1],
        )
        .unwrap();
    // size: is yours, ssize: the site's (only where known); both in MB, decimals allowed.
    assert_eq!(find(&l, "size:>=20"), vec![l.summer, l.winter]);
    assert_eq!(find(&l, "size:<4.5"), vec![l.inbox]);
    assert_eq!(find(&l, "ssize:>45"), vec![l.winter]);
    assert_eq!(find(&l, "ssize:<100"), vec![l.summer, l.winter]);
    // Units: k, m, g (with or without b / ib, any case); a bare number is MB.
    assert_eq!(find(&l, "size:>=20480k"), find(&l, "size:>=20"));
    assert_eq!(find(&l, "size:<0.0044G"), vec![l.inbox]);
    assert_eq!(find(&l, "ssize:>45MB"), vec![l.winter]);
    assert_eq!(find(&l, "size:>1g"), Vec::<i64>::new());
    // Noticeably smaller than on the site (under 90%): winter, at 40%; summer, at 98%, is not.
    assert_eq!(
        find(&l, "internal:\"smaller than on site\""),
        vec![l.winter]
    );
    assert_eq!(find(&l, "internal:smallerthanonsite"), vec![l.winter]);
    let why = pandeh_core::status::of(&l.conn, l.winter).unwrap();
    assert!(
        why.iter()
            .any(|(m, w)| *m == pandeh_core::status::Marker::SmallerThanSite
                && w.contains("20.0 MB")
                && w.contains("50.0 MB")),
        "{why:?}"
    );
    // An archive's size varies (resampled or original): never marked, unless PandEH
    // downloaded it image by image.
    l.conn
        .execute("UPDATE galleries SET kind=1 WHERE id=?1", [l.winter])
        .unwrap();
    assert!(find(&l, "internal:smallerthanonsite").is_empty());
    pandeh_core::internal::set(
        &l.conn,
        l.winter,
        pandeh_core::internal::IMAGE_DOWNLOAD,
        true,
    )
    .unwrap();
    assert_eq!(find(&l, "internal:smallerthanonsite"), vec![l.winter]);
    // Ignore file sizes (a library of scraped images): nothing is marked.
    db::set_setting(&l.conn, pandeh_core::status::IGNORE_SIZES, "1").unwrap();
    assert!(find(&l, "internal:smallerthanonsite").is_empty());
    // Searching by size still works.
    assert_eq!(find(&l, "ssize:>45"), vec![l.winter]);
}

#[test]
fn categories_come_first_in_their_colours_whichever_tagsets_are_on() {
    use pandeh_core::styles;
    let l = lib();
    tags::add(
        &l.conn,
        l.summer,
        "category",
        "doujinshi",
        tags::SOURCE_USER,
    )
    .unwrap();
    let doujinshi: i64 = l
        .conn
        .query_row(
            "SELECT id FROM tags WHERE namespace='category' AND name='doujinshi'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    // Only a tagset of the user's own is on (not the Default one, which has the categories),
    // with a heavy tag and no categories.
    l.conn.execute("UPDATE tagsets SET enabled=0", []).unwrap();
    let set = styles::create_tagset(&l.conn, "test 2").unwrap();
    styles::update_tagset(&l.conn, set, "test 2", true, "").unwrap();
    styles::set_style(&l.conn, set, "language:english", "", 99, false).unwrap();
    let eff = styles::effective(&l.conn).unwrap();
    let cat = eff[&doujinshi];
    assert_eq!(
        (cat.color, cat.weight, cat.hidden),
        (
            Some(styles::category_color("doujinshi")),
            styles::CATEGORY_WEIGHT,
            false
        )
    );
    let english: i64 = l
        .conn
        .query_row(
            "SELECT id FROM tags WHERE namespace='language' AND name='english'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        eff[&doujinshi].weight > eff[&english].weight,
        "the category goes before even a weight of 99"
    );
    // A colour the tagset gives a category wins.
    styles::set_style(&l.conn, set, "category:doujinshi", "#123456", 50, false).unwrap();
    let cat = styles::effective(&l.conn).unwrap()[&doujinshi];
    assert_eq!(
        (cat.color, cat.weight),
        (styles::parse_color("#123456"), 50)
    );
}

#[test]
fn hidden_galleries_are_left_out_until_asked_for() {
    use pandeh_core::{history, internal, versions};
    let mut l = lib();
    let (summer, winter) = (l.summer, l.winter);
    history::change(&l.conn, "hidden", "Hidden: one", &[summer], |c| {
        internal::set(c, summer, internal::HIDDEN, true)
    })
    .unwrap();
    assert_eq!(internal::hidden(&l.conn).unwrap(), [summer].into());
    assert_eq!(find(&l, ""), [winter, l.kanji, l.inbox]);
    assert!(find(&l, "artist:akane").iter().all(|id| *id != summer));

    // Shown when chosen, or when the search asks for them (however it is typed).
    let shown = ListSpec {
        show_hidden_galleries: true,
        ..Default::default()
    };
    assert_eq!(list_ids(&l.conn, &shown).unwrap().len(), 4);
    assert!(shown.lists_hidden() && !shown.asks_for_hidden());
    assert_eq!(find(&l, "internal:hidden"), [summer]);
    assert_eq!(find(&l, "internal:Hidden"), [summer]);
    assert_eq!(find(&l, "-internal:hidden"), [winter, l.kanji, l.inbox]);
    // Hiding by tag highlights is another thing.
    let tags_too = ListSpec {
        show_hidden: true,
        ..Default::default()
    };
    assert_eq!(list_ids(&l.conn, &tags_too).unwrap().len(), 3);

    // It is that copy's own: taking its place does not hide the other.
    versions::carry_over(&l.conn, summer, winter).unwrap();
    assert!(!internal::has(&l.conn, winter, internal::HIDDEN).unwrap());

    // Taken back with Undo.
    let id = history::list(&l.conn, 10)
        .unwrap()
        .into_iter()
        .find(|e| e.kind == "hidden")
        .unwrap()
        .id;
    history::undo(&mut l.conn, id).unwrap();
    assert_eq!(find(&l, "").len(), 4);
}
