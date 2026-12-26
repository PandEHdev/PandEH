//! Lookup statistics: every decision the lookup makes about a gallery (matched
//! on its own, sent to review, not found, failed) and every verdict given in
//! review (the top match was right, another one was, the gallery is elsewhere,
//! none of these), plus automatic matches later taken back. Each is kept with
//! the matcher version that made it, the confidence, and both titles, so a
//! change to the matching can be measured against what came before.

use anyhow::Result;
use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection};
use std::path::Path;

// The lookup's own outcomes.
/// Matched without asking.
pub const AUTO: &str = "auto";
/// Sent to review.
pub const REVIEW: &str = "review";
/// Nothing close enough found.
pub const NONE: &str = "none";
/// The site could not be read for it.
pub const FAILED: &str = "failed";
// What was made of it.
/// A candidate accepted in review; `rank` 0 is the lookup's own top pick.
pub const ACCEPT: &str = "accept";
/// "None of these" in review.
pub const REJECT: &str = "reject";
/// "None of these", skipped for later.
pub const SKIP: &str = "skip";
/// Linked by hand to a gallery the search did not offer.
pub const ELSEWHERE: &str = "elsewhere";
/// A verdict's detail when it was a language model's suggestion accepted (the AI check):
/// not the user's own judgement, so left out of how often the lookup was right.
pub const AI: &str = "ai";
/// The latest review verdict on this gallery came from an accepted AI suggestion.
pub fn mark_ai(conn: &Connection, gallery_id: i64, site: &str) -> Result<()> {
    conn.execute(
        &format!("UPDATE lookup_events SET detail='{AI}' WHERE id=(SELECT MAX(id) FROM lookup_events WHERE gallery_id=?1 AND site=?2 AND kind IN ({VERDICTS}))"),
        params![gallery_id, site],
    )?;
    Ok(())
}

/// An automatic match whose link was removed afterwards.
pub const UNDONE: &str = "undone";

const OUTCOMES: &str = "'auto', 'review', 'none', 'failed'";
const VERDICTS: &str = "'accept', 'reject', 'skip', 'elsewhere'";

#[derive(Clone, Debug, Default)]
pub struct Event<'a> {
    pub at: i64,
    pub gallery_id: i64,
    pub site: &'a str,
    pub kind: &'a str,
    /// "version" (an older version matched), "recheck" (matched on re-checking reviews), ...
    pub detail: &'a str,
    pub confidence: f64,
    pub rank: Option<i64>,
    pub matcher: i64,
    pub remote_title: &'a str,
    pub remote_pages: i64,
}

/// Keep one event. The gallery's own title and page count are copied in.
pub fn record(conn: &Connection, e: &Event) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO lookup_events(at, gallery_id, site, kind, detail, confidence, rank, matcher, local_title, local_pages, remote_title, remote_pages)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                 COALESCE((SELECT folder_name FROM galleries WHERE id=?2), ''), COALESCE((SELECT page_count FROM galleries WHERE id=?2), 0), ?9, ?10)",
    )?
    .execute(params![e.at, e.gallery_id, e.site, e.kind, e.detail, e.confidence, e.rank, e.matcher, e.remote_title, e.remote_pages])?;
    Ok(())
}

/// A gallery matched automatically lost its link: counted against the match that made it.
pub fn auto_undone(conn: &Connection, gallery_id: i64, at: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO lookup_events(at, gallery_id, site, kind, detail, confidence, rank, matcher, local_title, local_pages, remote_title, remote_pages)
         SELECT ?2, gallery_id, site, 'undone', detail, confidence, NULL, matcher, local_title, local_pages, remote_title, remote_pages
           FROM lookup_events WHERE gallery_id=?1 AND kind='auto' ORDER BY at DESC, id DESC LIMIT 1",
        params![gallery_id, at],
    )?;
    Ok(())
}

/// Which events to count.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    pub since: Option<i64>,
    pub matcher: Option<i64>,
    pub site: Option<String>,
}

impl Filter {
    fn sql(&self) -> (String, Vec<Value>) {
        let mut cond = vec!["1=1".to_string()];
        let mut values = Vec::new();
        if let Some(s) = self.since {
            cond.push("at>=?".into());
            values.push(Value::Integer(s));
        }
        if let Some(m) = self.matcher {
            cond.push("matcher=?".into());
            values.push(Value::Integer(m));
        }
        if let Some(s) = &self.site {
            cond.push("site=?".into());
            values.push(Value::Text(s.clone()));
        }
        (cond.join(" AND "), values)
    }
}

/// Reviewed galleries at or above a confidence: how many had the right top match.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AtThreshold {
    pub threshold: f64,
    pub right: i64,
    pub wrong: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    /// Gallery and site pairs the lookup came to a decision on (the latest one counts).
    pub searched: i64,
    pub auto: i64,
    /// Of `auto`: matched by reading back to an older version.
    pub auto_version: i64,
    /// Of `auto`: matched when the reviews were re-checked.
    pub auto_recheck: i64,
    pub review: i64,
    pub none: i64,
    pub failed: i64,
    /// Reviews settled (the latest verdict counts).
    pub reviewed: i64,
    /// The lookup's top pick was right.
    pub top_right: i64,
    /// Another candidate it offered was right.
    pub other_right: i64,
    /// The right gallery was not among those offered.
    pub elsewhere: i64,
    /// None of these, no link given.
    pub none_of_these: i64,
    /// Automatic matches whose link was later removed.
    pub undone: i64,
    /// Reviewed galleries by confidence, for choosing the accept threshold.
    pub thresholds: Vec<AtThreshold>,
    /// Mean confidence of reviews whose top pick was right, and of the rest.
    pub mean_right: Option<f64>,
    pub mean_wrong: Option<f64>,
    /// When the first counted event happened.
    pub first_at: Option<i64>,
    /// The maker search (a trial): galleries it was tried on, all of which the title
    /// searches (and the cover check) had not found.
    pub maker: MakerTrial,
}

/// What the maker search made of the galleries nothing else found (detail "maker").
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MakerTrial {
    pub tried: i64,
    pub auto: i64,
    pub review: i64,
    /// Still not found.
    pub none: i64,
    /// Its reviews, settled: the top pick right, another one right, wrong (elsewhere or none of these).
    pub top_right: i64,
    pub other_right: i64,
    pub wrong: i64,
    /// Its automatic matches whose link was removed afterwards.
    pub undone: i64,
}

/// The detail the maker search's decisions carry.
pub const MAKER: &str = "maker";

impl Stats {
    /// Of the galleries the lookup decided on, the share it matched itself.
    pub fn auto_rate(&self) -> Option<f64> {
        (self.searched > 0).then(|| self.auto as f64 / self.searched as f64)
    }

    /// Of the settled reviews, the share whose top pick was right.
    pub fn top_rate(&self) -> Option<f64> {
        (self.reviewed > 0).then(|| self.top_right as f64 / self.reviewed as f64)
    }

    /// Of the automatic matches, the share taken back.
    pub fn undone_rate(&self) -> Option<f64> {
        (self.auto > 0).then(|| self.undone as f64 / self.auto as f64)
    }
}

/// The latest event of these kinds for each gallery and site, as (kind, detail, confidence, rank).
fn latest(
    conn: &Connection,
    kinds: &str,
    f: &Filter,
) -> Result<Vec<(String, String, f64, Option<i64>)>> {
    latest_where(conn, kinds, "1", f)
}

fn latest_where(
    conn: &Connection,
    kinds: &str,
    extra: &str,
    f: &Filter,
) -> Result<Vec<(String, String, f64, Option<i64>)>> {
    let (cond, values) = f.sql();
    let sql = format!(
        "SELECT kind, detail, confidence, rank FROM (
           SELECT kind, detail, confidence, rank, ROW_NUMBER() OVER (PARTITION BY gallery_id, site ORDER BY at DESC, id DESC) AS n
             FROM lookup_events WHERE kind IN ({kinds}) AND {extra} AND {cond}) WHERE n=1"
    );
    let mut st = conn.prepare(&sql)?;
    let rows = st.query_map(params_from_iter(values), |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn stats(conn: &Connection, f: &Filter) -> Result<Stats> {
    let mut s = Stats::default();
    for (kind, detail, _, _) in latest(conn, OUTCOMES, f)? {
        s.searched += 1;
        if detail == MAKER {
            s.maker.tried += 1;
            match kind.as_str() {
                AUTO => s.maker.auto += 1,
                REVIEW => s.maker.review += 1,
                NONE => s.maker.none += 1,
                _ => {}
            }
        }
        match kind.as_str() {
            AUTO => {
                s.auto += 1;
                s.auto_version += (detail == "version") as i64;
                s.auto_recheck += (detail == "recheck") as i64;
            }
            REVIEW => s.review += 1,
            NONE => s.none += 1,
            _ => s.failed += 1,
        }
    }
    // Your own verdicts: an AI suggestion accepted says what the model thought, not you.
    let verdicts = latest_where(conn, VERDICTS, &format!("detail<>'{AI}'"), f)?;
    let mut right = Vec::new();
    let mut wrong = Vec::new();
    for (kind, _, confidence, rank) in &verdicts {
        s.reviewed += 1;
        match (kind.as_str(), rank) {
            (ACCEPT, Some(0)) => {
                s.top_right += 1;
                right.push(*confidence);
            }
            (ACCEPT, _) => {
                s.other_right += 1;
                wrong.push(*confidence);
            }
            (ELSEWHERE, _) => {
                s.elsewhere += 1;
                wrong.push(*confidence);
            }
            _ => {
                s.none_of_these += 1;
                wrong.push(*confidence);
            }
        }
    }
    let mean = |v: &[f64]| (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64);
    s.mean_right = mean(&right);
    s.mean_wrong = mean(&wrong);
    s.thresholds = (0..10)
        .map(|i| {
            let t = 0.5 + i as f64 * 0.05;
            AtThreshold {
                threshold: t,
                right: right.iter().filter(|c| **c >= t - 1e-9).count() as i64,
                wrong: wrong.iter().filter(|c| **c >= t - 1e-9).count() as i64,
            }
        })
        .collect();
    // Verdicts on the reviews the maker search made: the latest verdict of each gallery
    // whose latest decision came from it.
    let (cond, values) = f.sql();
    let sql = format!(
        "WITH v AS (SELECT gallery_id, site, kind, rank, ROW_NUMBER() OVER (PARTITION BY gallery_id, site ORDER BY at DESC, id DESC) AS n
                      FROM lookup_events WHERE kind IN ({VERDICTS}, 'undone') AND {cond}),
              o AS (SELECT gallery_id, site, detail, ROW_NUMBER() OVER (PARTITION BY gallery_id, site ORDER BY at DESC, id DESC) AS n
                      FROM lookup_events WHERE kind IN ({OUTCOMES}))
         SELECT v.kind, v.rank FROM v JOIN o ON o.gallery_id=v.gallery_id AND o.site=v.site AND o.n=1
          WHERE v.n=1 AND o.detail='{MAKER}'"
    );
    let mut st = conn.prepare(&sql)?;
    let rows = st.query_map(params_from_iter(values), |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?))
    })?;
    for row in rows {
        match row? {
            (k, Some(0)) if k == ACCEPT => s.maker.top_right += 1,
            (k, _) if k == ACCEPT => s.maker.other_right += 1,
            (k, _) if k == UNDONE => s.maker.undone += 1,
            _ => s.maker.wrong += 1,
        }
    }
    let (cond, values) = f.sql();
    s.undone = conn.query_row(
        &format!(
            "SELECT COUNT(DISTINCT gallery_id) FROM lookup_events WHERE kind='undone' AND {cond}"
        ),
        params_from_iter(values.clone()),
        |r| r.get(0),
    )?;
    s.first_at = conn.query_row(
        &format!("SELECT MIN(at) FROM lookup_events WHERE {cond}"),
        params_from_iter(values),
        |r| r.get(0),
    )?;
    Ok(s)
}

/// Matcher versions seen, newest first: (version, events, first event).
pub fn matchers(conn: &Connection) -> Result<Vec<(i64, i64, i64)>> {
    let mut st = conn.prepare("SELECT matcher, COUNT(*), MIN(at) FROM lookup_events GROUP BY matcher ORDER BY matcher DESC")?;
    let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Galleries worth a look when improving the matching.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cases {
    /// Sent to review, and the top pick was right: the matching was too unsure. Least sure first.
    Missed,
    /// The top pick was wrong: another candidate, a gallery elsewhere, or an automatic match taken back. Surest first.
    Wrong,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Case {
    pub at: i64,
    pub gallery_id: i64,
    pub site: String,
    pub kind: String,
    pub confidence: f64,
    pub local_title: String,
    pub local_pages: i64,
    pub remote_title: String,
    pub remote_pages: i64,
}

pub fn cases(conn: &Connection, f: &Filter, which: Cases, limit: usize) -> Result<Vec<Case>> {
    let (cond, mut values) = f.sql();
    let (kinds, order) = match which {
        Cases::Missed => ("kind='accept' AND rank=0", "confidence ASC"),
        Cases::Wrong => (
            "((kind='accept' AND rank>0) OR kind='elsewhere' OR kind='undone')",
            "confidence DESC",
        ),
    };
    values.push(Value::Integer(limit as i64));
    let sql = format!(
        "SELECT at, gallery_id, site, kind, confidence, local_title, local_pages, remote_title, remote_pages FROM (
           SELECT *, ROW_NUMBER() OVER (PARTITION BY gallery_id, site ORDER BY at DESC, id DESC) AS n FROM lookup_events
            WHERE kind IN ('accept', 'reject', 'skip', 'elsewhere', 'undone') AND {cond})
          WHERE n=1 AND {kinds} ORDER BY {order} LIMIT ?"
    );
    let mut st = conn.prepare(&sql)?;
    let rows = st.query_map(params_from_iter(values), |r| {
        Ok(Case {
            at: r.get(0)?,
            gallery_id: r.get(1)?,
            site: r.get(2)?,
            kind: r.get(3)?,
            confidence: r.get(4)?,
            local_title: r.get(5)?,
            local_pages: r.get(6)?,
            remote_title: r.get(7)?,
            remote_pages: r.get(8)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Every event, as CSV (titles included), for a closer look elsewhere. Returns how many.
pub fn export_csv(conn: &Connection, path: &Path) -> Result<usize> {
    let quote = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
    let mut out = String::from("at,gallery_id,site,kind,detail,confidence,rank,matcher,local_title,local_pages,remote_title,remote_pages\n");
    let mut st = conn.prepare(
        "SELECT at, gallery_id, site, kind, detail, confidence, rank, matcher, local_title, local_pages, remote_title, remote_pages FROM lookup_events ORDER BY at, id",
    )?;
    let mut rows = st.query([])?;
    let mut n = 0;
    while let Some(r) = rows.next()? {
        let rank: Option<i64> = r.get(6)?;
        out.push_str(&format!(
            "{},{},{},{},{},{:.4},{},{},{},{},{},{}\n",
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            quote(&r.get::<_, String>(2)?),
            r.get::<_, String>(3)?,
            quote(&r.get::<_, String>(4)?),
            r.get::<_, f64>(5)?,
            rank.map(|r| r.to_string()).unwrap_or_default(),
            r.get::<_, i64>(7)?,
            quote(&r.get::<_, String>(8)?),
            r.get::<_, i64>(9)?,
            quote(&r.get::<_, String>(10)?),
            r.get::<_, i64>(11)?,
        ));
        n += 1;
    }
    std::fs::write(path, out)?;
    Ok(n)
}
