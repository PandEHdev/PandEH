//! Shown titles: which parts of a gallery's name they include, and sorting by them.

use pandeh_core::meta::TitleParts;
use pandeh_core::query::{list_rows, ListSpec, SortKey};
use pandeh_core::{db, meta};

const NAME: &str = "(Event 28) [Circle (Artist)] Title Words (Some Parody) [English] [Digital]";

fn parts(names: &[&str]) -> TitleParts {
    let mut p = TitleParts::NONE;
    for n in names {
        p.set(n, true);
    }
    p
}

#[test]
fn titles_show_the_chosen_parts() {
    let title = meta::default_title(NAME);
    assert_eq!(title, "Title Words");
    // Nothing: the title. Everything: the folder name as it is.
    assert_eq!(TitleParts::NONE.show(NAME, &title), "Title Words");
    assert_eq!(TitleParts::ALL.show(NAME, &title), NAME);
    // Event and circle hidden: "[Artist] Title".
    assert_eq!(
        parts(&["artist"]).show(NAME, &title),
        "[Artist] Title Words"
    );
    assert_eq!(
        parts(&["artist", "language"]).show(NAME, &title),
        "[Artist] Title Words [English]"
    );
    assert_eq!(
        parts(&["circle"]).show(NAME, &title),
        "[Circle] Title Words"
    );
    assert_eq!(
        parts(&["circle", "artist", "parody", "extras"]).show(NAME, &title),
        "[Circle (Artist)] Title Words (Some Parody) [Digital]"
    );
    assert_eq!(
        parts(&["event", "artist"]).show(NAME, &title),
        "(Event 28) [Artist] Title Words"
    );
    // A name with only an artist, and one with none of the parts.
    assert_eq!(
        parts(&["circle", "artist"]).show("[Solo] Plain [English]", "Plain"),
        "[Solo] Plain"
    );
    assert_eq!(
        parts(&["artist", "language"]).show("Just a title", "Just a title"),
        "Just a title"
    );
    // The lookup's uncut title from the site is used for the title part.
    assert_eq!(
        parts(&["artist"]).show(
            "[Artist] Title Cut Sho [English]",
            "Title Cut Short By Windows"
        ),
        "[Artist] Title Cut Short By Windows"
    );
    // Settings round trip.
    let p = parts(&["artist", "language"]);
    assert_eq!(TitleParts::from_setting(&p.to_setting()), p);
    assert_eq!(TitleParts::from_setting(""), TitleParts::NONE);
}

#[test]
fn sorting_by_title_goes_by_the_title_alone() {
    let conn = db::open_in_memory().unwrap();
    let root = db::add_root(&conn, "lib", "x", db::RootRole::Library).unwrap();
    // Events sort first in the folder names; artists in the other order.
    let names = [
        "(A Event) [Circle (Zed)] Apple",
        "(B Event) [Circle (Amy)] Banana",
        "(C Event) [Other (Mia)] Cherry",
    ];
    for (i, n) in names.iter().enumerate() {
        conn.execute(
            "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, ?2, ?2, ?3, ?4, 1, 0, 0, ?5)",
            pandeh_core::rusqlite::params![root, n, meta::default_title(n), format!("fp{i}"), i as i64],
        )
        .unwrap();
    }
    let order = |p: TitleParts, desc: bool| -> Vec<i64> {
        let spec = ListSpec {
            sort: SortKey::Title,
            desc,
            ..Default::default()
        };
        list_rows(&conn, &spec, p)
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect()
    };
    // By the title alone, whatever parts are shown around it: Apple, Banana, Cherry, not
    // by artist (Amy, Mia, Zed) nor circle. The Folder name sort is for whole names.
    assert_eq!(order(TitleParts::NONE, false), [1, 2, 3]);
    assert_eq!(order(TitleParts::ALL, false), [1, 2, 3]);
    assert_eq!(order(parts(&["artist"]), false), [1, 2, 3]);
    assert_eq!(
        order(
            parts(&["circle", "artist", "parody", "language", "extras"]),
            true
        ),
        [3, 2, 1]
    );
    // Jumping by letter uses the same text.
    let names = pandeh_core::query::jump_names(&conn, SortKey::Title, parts(&["artist"])).unwrap();
    assert_eq!(names[&2], "Banana");
}

#[test]
fn curly_groups_do_not_hide_the_language_before_them() {
    let p = meta::parse_folder_name(
        "[Kawasemi] Natsukaze no Kyoukai (COMIC Sora 2025-08) [English] {Quillfern} [Digital]",
    );
    assert_eq!(p.title.as_deref(), Some("Natsukaze no Kyoukai"));
    assert!(
        p.tags
            .contains(&("language".to_string(), "english".to_string())),
        "{:?}",
        p.tags
    );
    let parts = meta::name_parts("[Kawasemi] Natsukaze no Kyoukai [English] {Quillfern} [Digital]");
    assert_eq!(parts.extras, ["{Quillfern}", "[Digital]"]);
}

#[test]
fn the_japanese_title_replaces_the_folder_names_when_chosen() {
    let jpn = "(C99) [TEAKETTLE (宮下一郎)] 白猫メイド喫茶、ひらきます。3 [英訳] [DL版]";
    let folder = "(C99) [TEAKETTLE (Miyashita Ichirou)] Shironeko Maid Kissa 3 [English] [Digital]";
    let title = meta::default_title(folder);
    let mut p = parts(&["artist"]);
    // Off: as before, whatever the site's Japanese title.
    assert_eq!(p.show_jp(folder, &title, jpn), p.show(folder, &title));
    // On: the Japanese title, with the parts taken from it.
    p.japanese = true;
    assert_eq!(
        p.show_jp(folder, &title, jpn),
        "[宮下一郎] 白猫メイド喫茶、ひらきます。3"
    );
    assert_eq!(
        TitleParts {
            japanese: true,
            ..TitleParts::NONE
        }
        .show_jp(folder, &title, jpn),
        "白猫メイド喫茶、ひらきます。3"
    );
    assert_eq!(
        TitleParts {
            japanese: true,
            ..TitleParts::ALL
        }
        .show_jp(folder, &title, jpn),
        jpn
    );
    // No Japanese title: the usual one.
    assert_eq!(
        p.show_jp(folder, &title, ""),
        "[Miyashita Ichirou] Shironeko Maid Kissa 3"
    );
    // Kept in the setting.
    assert_eq!(TitleParts::from_setting(&p.to_setting()), p);
    assert!(p.to_setting().contains("japanese"));
}

#[test]
fn a_card_reads_its_gallery_cover_and_japanese_title() {
    let conn = db::open_in_memory().unwrap();
    let root = db::add_root(&conn, "library", "x", db::RootRole::Library).unwrap();
    conn.execute(
        "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at, site_title_jpn)
         VALUES (?1, 'a', 'A [English]', 'A', 'fp', 2, 10, 0, 0, '日本語の題')",
        [root],
    )
    .unwrap();
    let id = conn.last_insert_rowid();
    conn.execute("INSERT INTO pages(gallery_id, idx, filename, size_bytes, mtime) VALUES (?1, 0, '01.jpg', 5, 7), (?1, 1, '02.jpg', 5, 7)", [id]).unwrap();
    let card = pandeh_core::query::card(&conn, id)
        .unwrap()
        .expect("a card");
    assert_eq!(card.g.title_jpn, "日本語の題");
    let cover = card.cover.expect("its cover");
    assert_eq!(
        (cover.filename.as_str(), cover.size_bytes, cover.mtime),
        ("01.jpg", 5, 7)
    );
    assert!(!card.newer_version && !card.newer_copy);
}

#[test]
fn a_title_set_by_hand_keeps_the_chosen_parts_around_it() {
    let folder = "[Kamomedou (Umi Kamome)] Tsuri ga Suki Sugiru Senpai | The Senpai Who Really Loves Fishing [English] [Translator]";
    let typed = "Tsuri ga Suki Sugiru Senpai 1 | The Senpai Who Really Loves Fishing 1";
    // Shown like any other title, with the parts from the folder name around what was typed.
    assert_eq!(
        TitleParts::ALL.show_edited(folder, typed),
        "[Kamomedou (Umi Kamome)] Tsuri ga Suki Sugiru Senpai 1 | The Senpai Who Really Loves Fishing 1 [English] [Translator]"
    );
    assert_eq!(
        parts(&["artist"]).shown(folder, typed, true, ""),
        "[Umi Kamome] Tsuri ga Suki Sugiru Senpai 1 | The Senpai Who Really Loves Fishing 1"
    );
    assert_eq!(TitleParts::NONE.shown(folder, typed, true, ""), typed);
    // Typed with its own brackets in front: as typed, not twice.
    let whole = "[Someone Else] My Own Name [English]";
    assert_eq!(TitleParts::ALL.show_edited(folder, whole), whole);

    // Sorting by title with every part shown puts it where it now reads: chapter 1 first.
    let conn = db::open_in_memory().unwrap();
    let root = db::add_root(&conn, "lib", "x", db::RootRole::Library).unwrap();
    let names = [
        "[Kamomedou (Umi Kamome)] Tsuri ga Suki Sugiru Senpai 2 [English]",
        "[Kamomedou (Umi Kamome)] Tsuri ga Suki Sugiru Senpai [English]",
    ];
    for (i, n) in names.iter().enumerate() {
        conn.execute(
            "INSERT INTO galleries(root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, ?2, ?2, ?3, ?4, 1, 0, 0, ?5)",
            pandeh_core::rusqlite::params![root, n, meta::default_title(n), format!("fp{i}"), i as i64],
        )
        .unwrap();
    }
    let order = || -> Vec<i64> {
        list_rows(
            &conn,
            &ListSpec {
                sort: SortKey::Title,
                desc: false,
                ..Default::default()
            },
            TitleParts::ALL,
        )
        .unwrap()
        .iter()
        .map(|r| r.id)
        .collect()
    };
    // The title typed decides where it goes, though every part is shown.
    pandeh_core::tags::set_title(&conn, 2, "Tsuri ga Suki Sugiru Senpai 1").unwrap();
    assert_eq!(order(), [2, 1]);
    pandeh_core::tags::set_title(&conn, 2, "Tsuri ga Suki Sugiru Senpai 3").unwrap();
    assert_eq!(order(), [1, 2]);
}

#[test]
fn a_title_typed_as_a_whole_name_is_read_as_one() {
    assert_eq!(
        meta::typed_title("[Sample Circle] Garden Walk Chapter 6: The Gate [English]"),
        "Garden Walk Chapter 6: The Gate"
    );
    assert_eq!(meta::typed_title(NAME), "Title Words");
    // A plain title stays as typed, brackets after the start too.
    assert_eq!(
        meta::typed_title("  Garden Walk Chapter 6 [Remake] "),
        "Garden Walk Chapter 6 [Remake]"
    );
    assert_eq!(
        meta::typed_title("Garden Walk (Part 2)"),
        "Garden Walk (Part 2)"
    );
}

#[test]
fn the_library_puts_a_title_before_the_same_one_with_a_number() {
    let conn = db::open_in_memory().unwrap();
    let root = db::add_root(&conn, "lib", "x", db::RootRole::Library).unwrap();
    for (id, title) in [
        (1, "Harbor Ch. 10"),
        (2, "Harbor Ch. 2-4 | The Harbor Ch. 2-4"),
        (3, "Harbor | The Harbor"),
        (4, "harbor ch. 5-7"),
    ] {
        conn.execute(
            "INSERT INTO galleries(id, root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, ?2, ?3, ?3, ?4, ?3, 1, 0, 0, ?1)",
            pandeh_core::rusqlite::params![id, root, format!("[Artist] {title} [English]"), title],
        )
        .unwrap();
    }
    for sort in [SortKey::Title, SortKey::Folder, SortKey::Artist] {
        for desc in [false, true] {
            let spec = ListSpec {
                sort,
                desc,
                ..Default::default()
            };
            let mut want = vec![3, 2, 4, 1];
            if desc {
                want.reverse();
            }
            assert_eq!(
                pandeh_core::query::list_ids(&conn, &spec).unwrap(),
                want,
                "{sort:?} {desc}"
            );
            let rows = list_rows(&conn, &spec, TitleParts::NONE).unwrap();
            assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), want);
        }
    }
}
