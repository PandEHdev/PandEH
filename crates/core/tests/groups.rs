//! Gallery groups against an in-memory index.

use pandeh_core::groups::{self, Ranking, Rule};
use pandeh_core::query::{list_ids, list_rows, random_pick, ListSpec, RandomOpts, SortKey};
use pandeh_core::rusqlite::{params, Connection};
use pandeh_core::{db, dupes, export, history, internal, tags, trash, versions};
use std::collections::HashSet;

struct Lib {
    conn: Connection,
    japanese: i64,
    english: i64,
    other_tl: i64,
    alone: i64,
}

fn gallery(conn: &Connection, name: &str, pages: i64, with: &[&str]) -> i64 {
    conn.execute(
        "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at)
         VALUES (1, ?1, ?1, ?2, ?1, ?3, 0, 0, 0)",
        params![name, pandeh_core::meta::default_title(name), pages],
    )
    .unwrap();
    let id = conn.last_insert_rowid();
    for t in with {
        let (ns, name) = tags::split(t);
        tags::add(conn, id, &ns, &name, tags::SOURCE_IMPORTED).unwrap();
    }
    id
}

fn lib() -> Lib {
    let conn = db::open_in_memory().unwrap();
    db::add_root(&conn, "library", "x", db::RootRole::Library).unwrap();
    let maker = "artist:mori";
    let en = "language:english";
    Lib {
        japanese: gallery(&conn, "[Mori] Paper Boats", 24, &[maker]),
        english: gallery(
            &conn,
            "[Mori] Paper Boats [English] [Lantern Scans]",
            25,
            &[maker, en],
        ),
        other_tl: gallery(
            &conn,
            "[Mori] Paper Boats [English] {Tidewater}",
            26,
            &[maker, en],
        ),
        alone: gallery(&conn, "[Mori] Quiet Harbor [English]", 25, &[maker, en]),
        conn,
    }
}

fn shown(l: &Lib, query: &str) -> Vec<i64> {
    let spec = ListSpec {
        sort: SortKey::Added,
        desc: false,
        query: query.into(),
        ..Default::default()
    };
    let ids = list_ids(&l.conn, &spec).unwrap();
    let rows = list_rows(&l.conn, &spec, Default::default()).unwrap();
    assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), ids);
    ids
}

fn all(l: &Lib) -> [i64; 3] {
    [l.japanese, l.english, l.other_tl]
}

fn undo_last(conn: &mut Connection) {
    let last = history::last_by_hand(conn).unwrap().unwrap();
    history::undo(conn, last.id).unwrap();
}

#[test]
fn a_group_is_listed_once_by_the_copy_ranked_first() {
    let mut l = lib();
    groups::group(&l.conn, &all(&l), None).unwrap();
    // English over Japanese, then the most pages.
    assert_eq!(shown(&l, ""), [l.other_tl, l.alone]);
    // A search only another copy matches shows that one.
    assert_eq!(shown(&l, "pages:<25"), [l.japanese]);
    let every = ListSpec {
        show_grouped: true,
        ..Default::default()
    };
    assert_eq!(list_ids(&l.conn, &every).unwrap().len(), 4);
    assert_eq!(list_ids(&l.conn, &every_grouped()).unwrap().len(), 3);
    // Drawn at random, it is drawn as one too.
    let mut drawn = HashSet::new();
    let mut rng = fastrand::Rng::with_seed(4);
    let (spec, opts) = (ListSpec::default(), RandomOpts::default());
    while let Some(id) = random_pick(&l.conn, &spec, &opts, &drawn, &mut rng).unwrap() {
        drawn.insert(id);
    }
    assert_eq!(drawn, HashSet::from([l.other_tl, l.alone]));

    // The copy that opens hidden, or marked for deletion: the next stands for the group.
    internal::set(&l.conn, l.other_tl, internal::HIDDEN, true).unwrap();
    assert_eq!(shown(&l, ""), [l.english, l.alone]);
    internal::set(&l.conn, l.other_tl, internal::HIDDEN, false).unwrap();
    trash::queue(&l.conn, l.other_tl).unwrap();
    assert_eq!(shown(&l, ""), [l.english, l.alone]);
    trash::unqueue(&l.conn, l.other_tl).unwrap();

    undo_last(&mut l.conn);
    assert_eq!(shown(&l, "").len(), 4);
    assert!(groups::list(&l.conn).unwrap().is_empty());
}

fn every_grouped() -> ListSpec {
    ListSpec {
        query: "internal:grouped".into(),
        show_grouped: true,
        ..Default::default()
    }
}

#[test]
fn the_ranking_and_a_groups_own_order_say_which_opens() {
    let mut l = lib();
    let set = |conn: &Connection, r: Vec<Rule>| {
        db::set_setting(conn, Ranking::SETTING, &Ranking(r).to_setting()).unwrap();
    };
    groups::group(&l.conn, &all(&l), None).unwrap();
    // A translator, however it is written, over the most pages.
    let lantern = Rule::Translator("lantern-scans".into());
    set(&l.conn, vec![Rule::Language("english".into()), lantern]);
    assert_eq!(shown(&l, "")[0], l.english);
    // No language tag is Japanese.
    set(&l.conn, vec![Rule::Language("japanese".into())]);
    assert_eq!(shown(&l, "")[0], l.japanese);
    // Set by hand, the translator counts over the name.
    groups::set_translator(&l.conn, l.other_tl, "Moth Club").unwrap();
    set(&l.conn, vec![Rule::Translator("Moth Club".into())]);
    assert_eq!(shown(&l, "translator:\"moth club\""), [l.other_tl]);
    assert_eq!(shown(&l, "")[0], l.other_tl);
    let copies = groups::copies(&l.conn, &[l.other_tl]).unwrap();
    assert!(copies[0].translator_set);

    // This group's own order, over any ranking.
    let group = groups::list(&l.conn).unwrap()[0].id;
    let order = [l.japanese, l.other_tl, l.english];
    groups::set_order(&l.conn, group, Some(&order)).unwrap();
    let g = groups::list(&l.conn).unwrap().remove(0);
    assert!(g.own_order);
    assert_eq!(g.ids(), order);
    undo_last(&mut l.conn);
    let g = groups::list(&l.conn).unwrap().remove(0);
    assert!(!g.own_order);
    assert_eq!(g.ids()[0], l.other_tl);

    // Kept as it was written, unknown lines aside.
    let r = Ranking::default();
    assert_eq!(Ranking::parse(&r.to_setting()), r);
    assert_eq!(
        Ranking::parse("language:\nmost pages\nsomething"),
        Ranking(vec![Rule::MostPages])
    );
}

#[test]
fn groups_join_shrink_and_come_back() {
    let mut l = lib();
    groups::group(&l.conn, &[l.japanese, l.english], Some(l.japanese)).unwrap();
    // One more joins at the end of the order made by hand.
    groups::group(&l.conn, &[l.english, l.other_tl], None).unwrap();
    let list = groups::list(&l.conn).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].ids(), [l.japanese, l.english, l.other_tl]);
    undo_last(&mut l.conn);
    assert_eq!(
        groups::list(&l.conn).unwrap()[0].ids(),
        [l.japanese, l.english]
    );
    // Two less one is no group.
    groups::take_out(&l.conn, l.english).unwrap();
    assert!(groups::list(&l.conn).unwrap().is_empty());
    assert!(groups::pairs(&l.conn).unwrap().is_empty());
    undo_last(&mut l.conn);
    let g = groups::list(&l.conn).unwrap().remove(0);
    assert!(g.own_order);
    assert_eq!(g.ids(), [l.japanese, l.english]);
    groups::ungroup(&l.conn, &[l.english]).unwrap();
    assert!(groups::list(&l.conn).unwrap().is_empty());
    assert!(groups::group(&l.conn, &[l.alone], None).is_err());
}

#[test]
fn grouped_copies_are_no_duplicates() {
    let l = lib();
    let save = |ids: &[i64]| {
        let group = dupes::Group {
            ids: ids.to_vec(),
            exact: true,
            score: 1.0,
            reasons: Vec::new(),
        };
        dupes::save(&l.conn, &[group], None, 1).unwrap();
    };
    save(&[l.english, l.other_tl]);
    assert_eq!(shown(&l, "internal:\"dupe checker\"").len(), 2);
    groups::group(&l.conn, &[l.english, l.other_tl], None).unwrap();
    assert!(dupes::saved(&l.conn).unwrap().is_empty());
    assert!(shown(&l, "internal:\"dupe checker\"").is_empty());
    // One that isn't in the group is still a duplicate of them.
    save(&[l.english, l.other_tl, l.alone]);
    assert_eq!(dupes::saved(&l.conn).unwrap().len(), 1);
    assert_eq!(shown(&l, "internal:\"dupe checker\"").len(), 2);
}

#[test]
fn a_newer_version_takes_the_older_ones_place() {
    let mut l = lib();
    groups::group(&l.conn, &[l.japanese, l.english], None).unwrap();
    let newer = gallery(
        &l.conn,
        "[Mori] Paper Boats [English] v2",
        30,
        &["language:english"],
    );
    versions::use_instead(&l.conn, l.english, newer, "a test", "Used the newer").unwrap();
    assert_eq!(groups::list(&l.conn).unwrap()[0].ids(), [newer, l.japanese]);
    undo_last(&mut l.conn);
    assert_eq!(
        groups::list(&l.conn).unwrap()[0].ids(),
        [l.english, l.japanese]
    );
}

#[test]
fn translations_are_suggested_until_turned_down() {
    let mut l = lib();
    // Not these: a chapter's worth of pages, another artist's, another title.
    gallery(
        &l.conn,
        "[Mori] Paper Boats [Korean]",
        6,
        &["artist:mori", "language:korean"],
    );
    gallery(
        &l.conn,
        "[Sato] Paper Boats [Korean]",
        25,
        &["artist:sato", "language:korean"],
    );
    // The site's title gives both names.
    let french = gallery(&l.conn, "Bateaux", 24, &["artist:mori", "language:french"]);
    l.conn
        .execute(
            "UPDATE galleries SET site_title='[Mori] Paper Boats | Bateaux de papier [French]' WHERE id=?1",
            [french],
        )
        .unwrap();
    let ids = |l: &Lib| -> Vec<Vec<i64>> {
        let sets = groups::suggest(&l.conn).unwrap();
        sets.iter()
            .map(|s| s.iter().map(|c| c.id).collect())
            .collect()
    };
    let first = [l.other_tl, l.english, l.japanese, french];
    assert_eq!(ids(&l), [first]);
    // One of them is something else after all.
    groups::not_the_same(&l.conn, &first, Some(french)).unwrap();
    assert_eq!(ids(&l), [first[..3].to_vec()]);
    undo_last(&mut l.conn);
    assert_eq!(ids(&l), [first]);
    // With some grouped, the rest is offered to that group.
    groups::group(&l.conn, &first[..3], None).unwrap();
    assert_eq!(ids(&l), [first]);
    groups::group(&l.conn, &first, None).unwrap();
    assert!(ids(&l).is_empty());
}

#[test]
fn groups_go_with_a_library_export() {
    let l = lib();
    groups::group(&l.conn, &all(&l), Some(l.japanese)).unwrap();
    let doc = export::export_library(&l.conn).unwrap();
    let mut there = lib();
    export::import_library(&mut there.conn, &doc).unwrap();
    let g = groups::list(&there.conn).unwrap().remove(0);
    assert!(g.own_order);
    assert_eq!(g.ids()[0], there.japanese);
    assert_eq!(g.copies.len(), 3);
    // Again changes nothing.
    export::import_library(&mut there.conn, &doc).unwrap();
    assert_eq!(groups::list(&there.conn).unwrap().len(), 1);
}

#[test]
fn a_name_says_who_translated_it() {
    let tl = |n: &str| pandeh_core::meta::translator_in(n);
    assert_eq!(
        tl("[Mori] Boats [English] [Lantern Scans]").as_deref(),
        Some("Lantern Scans")
    );
    assert_eq!(
        tl("[Mori] Boats [English] {Tidewater} [Digital]").as_deref(),
        Some("Tidewater")
    );
    assert_eq!(tl("[Mori] Boats [English] [Decensored] [Digital]"), None);
    assert_eq!(tl("[Mori] Boats [English] [2024-05-01] (1)"), None);
    // An original has none; a Chinese group's name says the language too.
    assert_eq!(tl("[Mori] Boats [Digital] [Some Note]"), None);
    assert_eq!(
        tl("[Mori] Boats [紙舟漢化組]").as_deref(),
        Some("紙舟漢化組")
    );
    assert_eq!(tl("[Mori] Boats [中国翻訳]"), None);
}
