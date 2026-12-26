//! Changes to a whole library: saved in steps, so that others can write meanwhile, and each
//! gallery's whole or not at all.

use pandeh_core::rusqlite::{params, Connection};
use pandeh_core::{db, dupes, history, meta, tags, trash};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A library of `n` invented galleries, each with a few tags.
fn library(path: &Path, n: i64) -> Connection {
    let conn = db::open(path).unwrap();
    let root = db::add_root(&conn, "lib", "x", db::RootRole::Library).unwrap();
    conn.execute_batch("BEGIN").unwrap();
    for i in 1..=n {
        let name = format!("[Circle {} (Artist {i})] Story {i} [English]", i % 500);
        conn.execute(
            "INSERT INTO galleries(id, root_id, path, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at, last_page)
             VALUES (?1, ?2, ?3, ?3, ?3, ?1, 20, 1000, 0, 0, 5)",
            params![i, root, name],
        )
        .unwrap();
        tags::add(&conn, i, "artist", &format!("artist {i}"), 0).unwrap();
        tags::add(&conn, i, "language", "english", 0).unwrap();
    }
    conn.execute_batch("COMMIT").unwrap();
    conn
}

fn count(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn one_that_fails_is_undone_and_the_rest_are_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let conn = library(&tmp.path().join("index.db"), 5);
    let steps = db::in_steps(&conn, &[1i64, 2, 3], |c, g| {
        tags::set_rating(c, *g, 4.0)?;
        anyhow::ensure!(*g != 2, "not this one");
        Ok(())
    })
    .unwrap();
    assert_eq!((steps.done, steps.failed), (2, 1));
    assert_eq!(steps.why.as_deref(), Some("not this one"));
    assert_eq!(
        count(&conn, "SELECT SUM(id) FROM galleries WHERE rating=4"),
        1 + 3
    );
    // Part of a transaction already begun: taken back with it.
    let tx = conn.unchecked_transaction().unwrap();
    db::in_steps(&tx, &[4i64, 5], |c, g| tags::set_rating(c, *g, 4.0)).unwrap();
    drop(tx);
    assert_eq!(
        count(&conn, "SELECT COUNT(*) FROM galleries WHERE rating=4"),
        2
    );
}

#[test]
fn a_change_in_steps_is_one_entry_to_undo() {
    let tmp = tempfile::tempdir().unwrap();
    let mut conn = library(&tmp.path().join("index.db"), 30);
    let ids: Vec<i64> = (1..=30).collect();
    history::change_steps(&conn, "read", "Reset", &ids, &ids, |c, g| {
        tags::reset_page(c, *g)
    })
    .unwrap();
    let at = |c: &Connection| count(c, "SELECT SUM(last_page) FROM galleries");
    assert_eq!(at(&conn), 0);
    let entries = history::list(&conn, 10).unwrap();
    assert_eq!(entries.len(), 1);
    history::undo(&mut conn, entries[0].id).unwrap();
    assert_eq!(at(&conn), 150);
    // Nothing done: nothing to undo.
    let done = history::change_steps(&conn, "read", "No", &ids, &ids, |_, _| anyhow::bail!("no"));
    assert_eq!(done.unwrap().failed, 30);
    assert_eq!(history::list(&conn, 10).unwrap().len(), 1);
}

#[test]
fn many_groups_of_duplicates_are_kept_as_one_is() {
    let tmp = tempfile::tempdir().unwrap();
    let mut conn = library(&tmp.path().join("index.db"), 8);
    conn.execute("UPDATE galleries SET page_count=30 WHERE id IN (2, 5)", [])
        .unwrap();
    conn.execute("UPDATE galleries SET rating=5 WHERE id=1", [])
        .unwrap();
    conn.execute("UPDATE galleries SET missing=1 WHERE id=6", [])
        .unwrap();
    // Equal copies: the first listed.
    let groups = [vec![1i64, 2, 3], vec![5, 6], vec![8, 7]];
    let mut kept = dupes::Kept::default();
    let steps = db::in_steps(&conn, &groups, |c, ids| {
        let best = dupes::most_pages(c, ids)?;
        kept.keep(c, ids, best)
    })
    .unwrap();
    assert_eq!((steps.done, steps.why), (3, None));
    let best: Vec<_> = kept.settled.iter().map(|s| s.1.unwrap()).collect();
    assert_eq!(best, [2, 5, 8]);
    assert_eq!(count(&conn, "SELECT rating FROM galleries WHERE id=2"), 5);
    let mut queued: Vec<i64> = trash::queued(&conn)
        .unwrap()
        .iter()
        .map(|q| q.gallery_id)
        .collect();
    queued.sort_unstable();
    assert_eq!((queued, kept.queued), (vec![1, 3, 7], 3));
    // The one already gone from disk is forgotten.
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM galleries WHERE id=6"), 0);
    // Each is undone by itself, the newest first.
    let last = history::list(&conn, 1).unwrap()[0].id;
    history::undo(&mut conn, last).unwrap();
    assert_eq!(trash::queued(&conn).unwrap().len(), 2);
}

/// The longest wait of a click that writes, while `job` runs on a thread of its own.
fn longest_wait(path: &Path, what: &str, job: impl FnOnce(&mut Connection) + Send + 'static) {
    let done = Arc::new(AtomicBool::new(false));
    let (mut theirs, ours) = (db::open(path).unwrap(), db::open(path).unwrap());
    let began = Instant::now();
    let thread = std::thread::spawn({
        let done = done.clone();
        move || {
            job(&mut theirs);
            done.store(true, Ordering::SeqCst);
        }
    });
    let (mut worst, mut clicks) = (Duration::ZERO, 0);
    while !done.load(Ordering::SeqCst) {
        let click = Instant::now();
        db::set_setting(&ours, "a_click", "1").unwrap();
        worst = worst.max(click.elapsed());
        clicks += 1;
        std::thread::sleep(Duration::from_millis(40));
    }
    thread.join().unwrap();
    println!(
        "{what}: {:.1} s, {clicks} clicks, the longest wait {} ms",
        began.elapsed().as_secs_f64(),
        worst.as_millis()
    );
    assert!(worst < Duration::from_secs(1), "{what}: {worst:?}");
}

/// cargo test --release -p pandeh-lookup --test steps -- --ignored --nocapture
#[test]
#[ignore = "a library of full size: some seconds"]
fn clicks_get_in_while_a_whole_library_is_changed() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("index.db");
    let n = 24_000;
    drop(library(&path, n));
    let ids: Vec<i64> = (1..=n).collect();
    let all = ids.clone();
    longest_wait(&path, "queue the library", move |c| {
        let q = pandeh_lookup::enqueue_counted(c, &["e-hentai", "chaika"], &all, 1).unwrap();
        assert_eq!(q.queued, all.len());
    });
    longest_wait(&path, "move the queue to other sites", move |c| {
        let moved = pandeh_lookup::hand_over_waiting(c, "e-hentai", "exhentai").unwrap();
        assert_eq!(moved, n as usize);
        assert_eq!(
            pandeh_lookup::reorder_waiting(c, &["chaika", "exhentai"]).unwrap(),
            n as usize
        );
    });
    let all = ids.clone();
    longest_wait(&path, "take it all off, with undo", move |c| {
        history::change_steps(c, "lookup", "All", &all, &all, |c, g| {
            pandeh_lookup::remove_entry(c, *g, "chaika")
        })
        .unwrap();
    });
    longest_wait(&path, "undo that", |c| {
        let id = history::list(c, 1).unwrap()[0].id;
        history::undo(c, id).unwrap();
        assert_eq!(count(c, "SELECT COUNT(*) FROM lookup_queue"), 24_000);
    });
    longest_wait(&path, "read the names again", |c| {
        assert_eq!(meta::reimport_names(c).unwrap().done, 24_000);
    });
    longest_wait(&path, "keep one of two, 2,000 times", |c| {
        let groups: Vec<Vec<i64>> = (0..2000).map(|i| vec![i * 2 + 1, i * 2 + 2]).collect();
        let mut kept = dupes::Kept::default();
        db::in_steps(c, &groups, |c, g| {
            let best = dupes::most_pages(c, g)?;
            kept.keep(c, g, best)
        })
        .unwrap();
        assert_eq!(kept.queued, 2000);
    });
}
