//! A gallery's chapters: page ranges with a title, as a site marks them (Koakuma's chapter
//! marks). Kept per gallery; the reader shows them and moves between them.

use anyhow::Result;
use rusqlite::{params, Connection};

/// Pages `first` to `last` (from 1, both included) under `title`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chapter {
    pub first: i64,
    pub last: i64,
    pub title: String,
}

/// Replace the gallery's chapters with what `site` marks (none clears them), and note when
/// the site was asked. Ranges that make no sense (backwards, before page 1) are left out.
pub fn set(
    conn: &Connection,
    gallery_id: i64,
    site: &str,
    chapters: &[Chapter],
    now_ms: i64,
) -> Result<()> {
    conn.execute("DELETE FROM chapters WHERE gallery_id=?1", [gallery_id])?;
    let mut st = conn.prepare_cached("INSERT OR REPLACE INTO chapters(gallery_id, first_page, last_page, title, site) VALUES (?1, ?2, ?3, ?4, ?5)")?;
    for c in chapters
        .iter()
        .filter(|c| c.first >= 1 && c.last >= c.first)
    {
        st.execute(params![gallery_id, c.first, c.last, c.title.trim(), site])?;
    }
    conn.execute(
        "UPDATE galleries SET chapters_read_at=?2 WHERE id=?1",
        params![gallery_id, now_ms],
    )?;
    Ok(())
}

/// The gallery's chapters, in page order.
pub fn get(conn: &Connection, gallery_id: i64) -> Result<Vec<Chapter>> {
    let mut st = conn.prepare_cached(
        "SELECT first_page, last_page, title FROM chapters WHERE gallery_id=?1 ORDER BY first_page",
    )?;
    let rows = st.query_map([gallery_id], |r| {
        Ok(Chapter {
            first: r.get(0)?,
            last: r.get(1)?,
            title: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The chapter holding `page` (from 0, as the reader counts), by its place in `chapters`.
pub fn at(chapters: &[Chapter], page: usize) -> Option<usize> {
    let p = page as i64 + 1;
    chapters.iter().rposition(|c| c.first <= p && p <= c.last)
}

/// The first page (from 0) of the next chapter after `page`, if there is one.
pub fn next_start(chapters: &[Chapter], page: usize) -> Option<usize> {
    let p = page as i64 + 1;
    chapters
        .iter()
        .map(|c| c.first)
        .filter(|f| *f > p)
        .min()
        .map(|f| (f - 1) as usize)
}

/// The first page (from 0) to go back to from `page`: the start of its own chapter when
/// past it, otherwise the start of the chapter before.
pub fn prev_start(chapters: &[Chapter], page: usize) -> Option<usize> {
    let p = page as i64 + 1;
    chapters
        .iter()
        .map(|c| c.first)
        .filter(|f| *f < p)
        .max()
        .map(|f| (f - 1) as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(first: i64, last: i64) -> Chapter {
        Chapter {
            first,
            last,
            title: format!("Part {first}"),
        }
    }

    #[test]
    fn moving_between_chapters() {
        let c = [ch(1, 10), ch(11, 20), ch(21, 30)];
        assert_eq!(at(&c, 0), Some(0));
        assert_eq!(at(&c, 10), Some(1));
        assert_eq!(at(&c, 40), None);
        assert_eq!(next_start(&c, 0), Some(10));
        assert_eq!(next_start(&c, 25), None);
        // Back to the start of this chapter first, then to the one before.
        assert_eq!(prev_start(&c, 14), Some(10));
        assert_eq!(prev_start(&c, 10), Some(0));
        assert_eq!(prev_start(&c, 0), None);
    }
}
