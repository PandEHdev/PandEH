//! Library statistics: queries over the existing tables and the read log.

use anyhow::Result;
use rusqlite::Connection;

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub galleries: i64,
    pub pages: i64,
    pub bytes: i64,
    pub favorites: i64,
    pub finished: i64,
    pub in_progress: i64,
    pub unread: i64,
    pub missing: i64,
    /// Artists with at least one gallery in the library.
    pub artists: i64,
    /// Most used tags per namespace: (namespace, [(name, galleries)]).
    pub top_tags: Vec<(String, Vec<(String, i64)>)>,
    /// (gallery id, title, times read)
    pub most_read: Vec<(i64, String, i64)>,
    /// Pages read per day for the last 60 days: (days since the Unix epoch, pages).
    pub pages_by_day: Vec<(i64, i64)>,
    pub pages_read_total: i64,
    /// Galleries added per month: ("YYYY-MM", count).
    pub growth: Vec<(String, i64)>,
}

pub fn collect(conn: &Connection) -> Result<Stats> {
    let mut s = Stats::default();
    (s.galleries, s.pages, s.bytes, s.favorites, s.finished, s.in_progress, s.unread) = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(page_count), 0), COALESCE(SUM(size_bytes), 0), COALESCE(SUM(favorite), 0),
                COALESCE(SUM(finished), 0),
                COALESCE(SUM(finished=0 AND last_read_at IS NOT NULL), 0),
                COALESCE(SUM(finished=0 AND last_read_at IS NULL), 0)
         FROM galleries WHERE missing=0",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
    )?;
    s.missing = conn.query_row("SELECT COUNT(*) FROM galleries WHERE missing=1", [], |r| {
        r.get(0)
    })?;
    s.artists = conn.query_row(
        "SELECT COUNT(DISTINCT t.id) FROM tags t JOIN gallery_tags gt ON gt.tag_id=t.id JOIN galleries g ON g.id=gt.gallery_id WHERE t.namespace='artist' AND g.missing=0",
        [],
        |r| r.get(0),
    )?;
    for ns in [
        "artist",
        "language",
        "parody",
        "group",
        "character",
        "female",
        "male",
        "",
    ] {
        let mut st = conn.prepare_cached("SELECT name, count FROM tags WHERE namespace=?1 AND count>0 ORDER BY count DESC, name LIMIT 12")?;
        let rows: Vec<(String, i64)> = st
            .query_map([ns], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        if !rows.is_empty() {
            s.top_tags.push((ns.to_string(), rows));
        }
    }
    {
        let mut st = conn.prepare("SELECT id, display_title, read_count FROM galleries WHERE read_count>0 AND missing=0 ORDER BY read_count DESC, last_read_at DESC LIMIT 15")?;
        s.most_read = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
    }
    {
        let since = crate::query::today() - 59;
        let mut st = conn.prepare(
            "SELECT day, SUM(pages) FROM read_log WHERE day>=?1 GROUP BY day ORDER BY day",
        )?;
        s.pages_by_day = st
            .query_map([since], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
    }
    s.pages_read_total =
        conn.query_row("SELECT COALESCE(SUM(pages), 0) FROM read_log", [], |r| {
            r.get(0)
        })?;
    {
        let mut st = conn.prepare(
            "SELECT strftime('%Y-%m', added_at / 1000, 'unixepoch') AS month, COUNT(*) FROM galleries WHERE missing=0 GROUP BY month ORDER BY month",
        )?;
        s.growth = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
    }
    Ok(s)
}

/// Galleries gone from disk (deleted or moved outside PandEH; their rows stay in case
/// they come back) that hold nothing of the user's: no rating, favorite, reading progress,
/// edited title, comment, hand-added tags, collections or site links.
const GONE_WITHOUT_DATA: &str = "FROM galleries g WHERE g.missing=1 AND g.rating=0 AND g.favorite=0 AND g.last_read_at IS NULL AND g.title_source=0 AND g.user_comment=''
      AND NOT EXISTS(SELECT 1 FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE gt.gallery_id=g.id AND gt.source=1 AND t.namespace<>'internal')
      AND NOT EXISTS(SELECT 1 FROM collection_items c WHERE c.gallery_id=g.id)
      AND NOT EXISTS(SELECT 1 FROM gallery_sources s WHERE s.gallery_id=g.id)";

/// How many galleries gone from disk hold nothing of the user's (see `forget_gone`).
pub fn gone_without_data(conn: &Connection) -> Result<i64> {
    Ok(
        conn.query_row(&format!("SELECT COUNT(*) {GONE_WITHOUT_DATA}"), [], |r| {
            r.get(0)
        })?,
    )
}

/// Forget the galleries gone from disk that hold nothing of the user's. Those with some of
/// their data stay, in case they come back. Returns how many were forgotten.
pub fn forget_gone(conn: &Connection) -> Result<usize> {
    Ok(conn.execute(
        &format!("DELETE FROM galleries WHERE id IN (SELECT g.id {GONE_WITHOUT_DATA})"),
        [],
    )?)
}
