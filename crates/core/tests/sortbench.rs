//! Timing of every sort on a large index. Run with:
//! `PANDEH_SORT_DB=<library.db> cargo test --release -p pandeh_core --test sortbench -- --ignored --nocapture`

use pandeh_core::query::{list_rows, ListSpec, SortKey};

#[test]
#[ignore]
fn time_every_sort() {
    let Some(path) = std::env::var_os("PANDEH_SORT_DB") else {
        return;
    };
    let conn = pandeh_core::db::open(std::path::Path::new(&path)).unwrap();
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM galleries", [], |r| r.get(0))
        .unwrap();
    let links: i64 = conn
        .query_row("SELECT COUNT(*) FROM gallery_tags", [], |r| r.get(0))
        .unwrap();
    println!("{n} galleries, {links} tag links");
    for sort in SortKey::ALL {
        for (full, parts) in [
            (false, pandeh_core::meta::TitleParts::NONE),
            (true, pandeh_core::meta::TitleParts::ALL),
        ] {
            let spec = ListSpec {
                sort,
                ..Default::default()
            };
            let t = std::time::Instant::now();
            let rows = list_rows(&conn, &spec, parts).unwrap();
            println!(
                "{:<16} full={full:<5} {:>5} rows {:>8.1?}",
                sort.label(),
                rows.len(),
                t.elapsed()
            );
        }
    }
}
