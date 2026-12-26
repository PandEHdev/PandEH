//! Benchmark command: measures the index against the spec's targets and
//! prints a markdown report. Later phases add their own rows.

use crate::synth;
use anyhow::Result;
use pandeh_core::{db, query, scan};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct BenchOptions {
    pub data: PathBuf,
    pub galleries: usize,
    pub pages: usize,
    pub size: (u32, u32),
    pub io_threads: usize,
    pub db: Option<PathBuf>,
}

struct Line {
    action: &'static str,
    target: Option<Duration>,
    measured: Duration,
    note: String,
}

fn ms(d: Duration) -> String {
    let v = d.as_secs_f64() * 1000.0;
    if v >= 1000.0 {
        format!("{:.2} s", v / 1000.0)
    } else if v >= 10.0 {
        format!("{v:.0} ms")
    } else {
        format!("{v:.2} ms")
    }
}

/// Median wall time of `f` over `n` runs.
fn median(n: usize, mut f: impl FnMut(usize) -> Result<()>) -> Result<Duration> {
    let mut times = Vec::with_capacity(n);
    for i in 0..n {
        let t = Instant::now();
        f(i)?;
        times.push(t.elapsed());
    }
    times.sort();
    Ok(times[n / 2])
}

pub fn run(o: &BenchOptions) -> Result<()> {
    if !synth::exists(&o.data) {
        println!(
            "generating {} galleries at {} ...",
            o.galleries,
            o.data.display()
        );
        let t = Instant::now();
        let (n, bytes) = synth::generate(&synth::GenOptions {
            out: o.data.clone(),
            galleries: o.galleries,
            pages: o.pages,
            width: o.size.0,
            height: o.size.1,
            inbox_pct: 2,
            archive_pct: 0,
            nested_pct: 0,
            seed: 1,
            anim: false,
        })?;
        println!(
            "generated {n} galleries, {:.0} MB, {:.1?}",
            bytes as f64 / 1e6,
            t.elapsed()
        );
    }

    // The database always lives on a local drive, like the real app's.
    let db_path =
        o.db.clone()
            .unwrap_or_else(|| std::env::temp_dir().join("pandeh-bench").join("bench.db"));
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", db_path.display()));
    }
    let mut conn = db::open(&db_path)?;
    db::add_root(
        &conn,
        "library",
        &o.data.join("library").to_string_lossy(),
        db::RootRole::Library,
    )?;
    if o.data.join("inbox").is_dir() {
        db::add_root(
            &conn,
            "inbox",
            &o.data.join("inbox").to_string_lossy(),
            db::RootRole::Inbox,
        )?;
    }
    let opts = scan::ScanOptions {
        io_threads: o.io_threads,
        force: false,
        trust_listing: None,
    };
    let mut lines: Vec<Line> = Vec::new();

    let first = scan::scan_all(&mut conn, &opts, &Arc::new(scan::ScanProgress::default()))?;
    crate::print_report(&first);
    lines.push(Line {
        action: "First scan (background)",
        target: None,
        measured: first.elapsed,
        note: format!(
            "{} galleries, {:.0}/s",
            first.added,
            first.added as f64 / first.elapsed.as_secs_f64().max(1e-9)
        ),
    });

    let again = scan::scan_all(&mut conn, &opts, &Arc::new(scan::ScanProgress::default()))?;
    crate::print_report(&again);
    lines.push(Line {
        action: "No-change rescan",
        target: Some(Duration::from_secs(5)),
        measured: again.elapsed,
        note: format!(
            "{} folders listed, {} changes",
            again.dirs_listed,
            again.added + again.updated + again.moved + again.missing
        ),
    });

    let total = query::count_galleries(&conn)?;
    let t = Instant::now();
    let reopened = db::open(&db_path)?;
    let first_page = query::list_newest(&reopened, None, 200)?;
    lines.push(Line {
        action: "Open database + first grid page (200 rows)",
        target: Some(Duration::from_secs(1)),
        measured: t.elapsed(),
        note: "index part of launch-to-grid".into(),
    });
    drop(reopened);

    // Walk the whole library by keyset pages; report the median page.
    let mut cursor = None;
    let mut page_times = Vec::new();
    let mut walked = 0;
    loop {
        let t = Instant::now();
        let rows = query::list_newest(&conn, cursor, 200)?;
        page_times.push(t.elapsed());
        let Some(last) = rows.last() else { break };
        walked += rows.len() as i64;
        cursor = Some((last.added_at, last.id));
    }
    page_times.sort();
    lines.push(Line {
        action: "Grid page query (keyset, 200 rows)",
        target: Some(Duration::from_millis(50)),
        measured: page_times[page_times.len() / 2],
        note: format!(
            "median of {} pages; worst {}",
            page_times.len(),
            ms(*page_times.last().unwrap())
        ),
    });
    assert_eq!(
        walked, total,
        "keyset walk must visit every gallery exactly once"
    );

    let ids: Vec<(i64, i64)> = {
        let mut st = conn.prepare("SELECT id, added_at FROM galleries WHERE missing=0")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut rng = fastrand::Rng::with_seed(7);
    let sample: Vec<(i64, i64)> = (0..500).map(|_| ids[rng.usize(..ids.len())]).collect();

    let d = median(sample.len(), |i| {
        let g = query::gallery(&conn, sample[i].0)?.expect("gallery");
        let p = query::pages(&conn, g.id)?;
        assert_eq!(p.len() as i64, g.page_count);
        Ok(())
    })?;
    lines.push(Line {
        action: "Open gallery (row + page list)",
        target: Some(Duration::from_millis(200)),
        measured: d,
        note: "index part of first-page-visible".into(),
    });

    let d = median(sample.len(), |i| {
        let (id, added) = sample[i];
        if let Some(n) = query::neighbor_newest(&conn, added, id, i % 2 == 0)? {
            query::pages(&conn, n)?;
        }
        Ok(())
    })?;
    lines.push(Line {
        action: "Next/previous gallery (lookup + page list)",
        target: Some(Duration::from_millis(150)),
        measured: d,
        note: String::new(),
    });

    let d = median(200, |_| {
        let id = query::random_gallery(&conn)?.expect("gallery");
        query::pages(&conn, id)?;
        Ok(())
    })?;
    lines.push(Line {
        action: "Random gallery (pick + page list)",
        target: Some(Duration::from_millis(150)),
        measured: d,
        note: String::new(),
    });

    search_bench(&mut conn, &mut lines)?;

    let pages_total: i64 = conn.query_row("SELECT COUNT(*) FROM pages", [], |r| r.get(0))?;
    let db_size = std::fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
    println!();
    println!("## Benchmark report");
    println!();
    println!(
        "Library: {} galleries, {} pages at `{}`. Database: {:.1} MB at `{}`. IO threads: {}.",
        total,
        pages_total,
        o.data.display(),
        db_size as f64 / 1e6,
        db_path.display(),
        o.io_threads
    );
    println!("First grid page returned {} rows.", first_page.len());
    println!();
    println!("| Action | Target | Measured | Result | Notes |");
    println!("| --- | --- | --- | --- | --- |");
    let mut failed = 0;
    for l in &lines {
        let (target, result) = match l.target {
            Some(t) => {
                let ok = l.measured <= t;
                failed += usize::from(!ok);
                (format!("under {}", ms(t)), if ok { "PASS" } else { "FAIL" })
            }
            None => ("—".to_string(), "—"),
        };
        println!(
            "| {} | {} | {} | {} | {} |",
            l.action,
            target,
            ms(l.measured),
            result,
            l.note
        );
    }
    println!();
    if failed > 0 {
        anyhow::bail!("{failed} benchmark target(s) missed");
    }
    Ok(())
}

/// Give every gallery realistic tags and ratings, then time searches.
fn search_bench(conn: &mut rusqlite::Connection, lines: &mut Vec<Line>) -> Result<()> {
    use pandeh_core::query::{list_ids, ListSpec, SortKey};
    let mut rng = fastrand::Rng::with_seed(11);
    let ids: Vec<i64> = {
        let mut st = conn.prepare("SELECT id FROM galleries")?;
        let rows = st.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let t = Instant::now();
    let tx = conn.transaction()?;
    let mut links = 0;
    for &id in &ids {
        let mut add = |ns: &str, name: String| -> Result<()> {
            links += 1;
            pandeh_core::tags::add(&tx, id, ns, &name, pandeh_core::tags::SOURCE_IMPORTED)
        };
        add("artist", format!("artist {}", rng.usize(..3000)))?;
        add(
            "language",
            ["english", "japanese", "chinese", "korean", "spanish"][rng.usize(..5)].to_string(),
        )?;
        if rng.u32(..10) < 7 {
            add("parody", format!("series {}", rng.usize(..200)))?;
        }
        for _ in 0..rng.usize(3..9) {
            let ns = if rng.bool() { "female" } else { "male" };
            // Skewed, like real tags: a few very common ones and a long tail.
            let n = (rng.f64().powi(3) * 400.0) as usize;
            add(ns, format!("trait {n}"))?;
        }
        tx.execute(
            "UPDATE galleries SET rating=?2, favorite=?3 WHERE id=?1",
            rusqlite::params![id, rng.i64(0..6), rng.u32(..20) == 0],
        )?;
    }
    tx.commit()?;
    println!(
        "tagged {} galleries with {links} tags in {:.1?}",
        ids.len(),
        t.elapsed()
    );

    let queries = [
        ("language:english", SortKey::Added),
        ("artist:\"artist 42\"", SortKey::Title),
        (
            "female:\"trait 0\" -male:\"trait 1\" language:english",
            SortKey::Added,
        ),
        (
            "female:\"trait 3\" female:\"trait 7\" pages:>15 rating:>=3",
            SortKey::Rating,
        ),
        ("-language:english -language:japanese", SortKey::Pages),
        ("summer", SortKey::Added),
        ("sum nig -garden", SortKey::Title),
        ("mmer", SortKey::Added),
        ("parody:series* fav:yes", SortKey::Size),
        ("tag:\"trait 12\" status:unread", SortKey::Random),
        ("", SortKey::Title),
    ];
    let mut worst = (Duration::ZERO, "");
    let mut total_hits = 0;
    for (q, sort) in queries {
        let spec = ListSpec {
            query: q.to_string(),
            sort,
            ..Default::default()
        };
        let mut hits = 0;
        let d = median(15, |_| {
            hits = list_ids(conn, &spec)?.len();
            Ok(())
        })?;
        total_hits += hits;
        if d > worst.0 {
            worst = (d, q);
        }
    }
    lines.push(Line {
        action: "Search or filter result (slowest of 11 queries)",
        target: Some(Duration::from_millis(50)),
        measured: worst.0,
        note: format!(
            "slowest: `{}`; {total_hits} hits across all queries",
            if worst.1.is_empty() {
                "(everything, by title)"
            } else {
                worst.1
            }
        ),
    });

    let inputs = [
        "a",
        "art",
        "artist:artist 1",
        "tr",
        "female:trait",
        "eng",
        "series 1",
    ];
    let mut worst = Duration::ZERO;
    for input in inputs {
        let d = median(15, |_| {
            pandeh_core::tags::suggest(conn, input, 10)?;
            Ok(())
        })?;
        worst = worst.max(d);
    }
    lines.push(Line {
        action: "Tag autocomplete (slowest of 7 inputs)",
        target: Some(Duration::from_millis(50)),
        measured: worst,
        note: String::new(),
    });

    let spec = ListSpec {
        query: "language:english".into(),
        ..Default::default()
    };
    let opts = pandeh_core::query::RandomOpts {
        unread_only: true,
        exclude_recent_days: 30,
        weight_rating: true,
    };
    let none = std::collections::HashSet::new();
    let d = median(50, |_| {
        pandeh_core::query::random_pick(conn, &spec, &opts, &none, &mut rng)?.expect("a pick");
        Ok(())
    })?;
    lines.push(Line {
        action: "Random gallery within a search, all options on",
        target: Some(Duration::from_millis(150)),
        measured: d,
        note: String::new(),
    });
    Ok(())
}
