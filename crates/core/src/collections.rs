//! Named, ordered groups of galleries (manual groupings and reading queues).

use anyhow::Result;
use rusqlite::{params, Connection};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Collection {
    pub id: i64,
    pub name: String,
    pub count: i64,
}

pub fn list(conn: &Connection) -> Result<Vec<Collection>> {
    let mut st = conn.prepare_cached(
        "SELECT c.id, c.name, (SELECT COUNT(*) FROM collection_items ci JOIN galleries g ON g.id=ci.gallery_id
                               WHERE ci.collection_id=c.id AND g.missing=0)
         FROM collections c ORDER BY c.name COLLATE NOCASE",
    )?;
    let rows = st.query_map([], |r| {
        Ok(Collection {
            id: r.get(0)?,
            name: r.get(1)?,
            count: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Create a collection (or return the existing one with that name).
pub fn create(conn: &Connection, name: &str) -> Result<i64> {
    conn.execute(
        "INSERT OR IGNORE INTO collections(name, created_at) VALUES (?1, ?2)",
        params![name.trim(), crate::now_ms()],
    )?;
    Ok(conn.query_row(
        "SELECT id FROM collections WHERE name=?1",
        [name.trim()],
        |r| r.get(0),
    )?)
}

pub fn rename(conn: &Connection, id: i64, name: &str) -> Result<()> {
    conn.execute(
        "UPDATE collections SET name=?2 WHERE id=?1",
        params![id, name.trim()],
    )?;
    Ok(())
}

pub fn delete(conn: &Connection, id: i64) -> Result<()> {
    conn.execute("DELETE FROM collections WHERE id=?1", [id])?;
    Ok(())
}

/// Append galleries, in the given order; ones already present keep their place.
pub fn add(conn: &Connection, id: i64, galleries: &[i64]) -> Result<()> {
    let mut next: i64 = conn.query_row(
        "SELECT COALESCE(MAX(position), 0) + 1 FROM collection_items WHERE collection_id=?1",
        [id],
        |r| r.get(0),
    )?;
    let mut st = conn.prepare_cached("INSERT OR IGNORE INTO collection_items(collection_id, gallery_id, position) VALUES (?1, ?2, ?3)")?;
    for g in galleries {
        next += st.execute(params![id, g, next])? as i64;
    }
    Ok(())
}

pub fn remove(conn: &Connection, id: i64, galleries: &[i64]) -> Result<()> {
    let mut st = conn
        .prepare_cached("DELETE FROM collection_items WHERE collection_id=?1 AND gallery_id=?2")?;
    for g in galleries {
        st.execute(params![id, g])?;
    }
    Ok(())
}

/// Move a gallery one step earlier (`delta` -1) or later (+1) in the collection.
pub fn shift(conn: &Connection, id: i64, gallery: i64, delta: i64) -> Result<()> {
    let items: Vec<(i64, i64)> = {
        let mut st = conn.prepare_cached("SELECT gallery_id, position FROM collection_items WHERE collection_id=?1 ORDER BY position")?;
        let rows = st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let Some(i) = items.iter().position(|x| x.0 == gallery) else {
        return Ok(());
    };
    let j = i as i64 + delta;
    if j < 0 || j >= items.len() as i64 {
        return Ok(());
    }
    let (a, b) = (items[i], items[j as usize]);
    let mut st = conn.prepare_cached(
        "UPDATE collection_items SET position=?3 WHERE collection_id=?1 AND gallery_id=?2",
    )?;
    st.execute(params![id, a.0, b.1])?;
    st.execute(params![id, b.0, a.1])?;
    Ok(())
}

/// Collections a gallery belongs to.
pub fn of_gallery(conn: &Connection, gallery: i64) -> Result<Vec<(i64, String)>> {
    let mut st = conn.prepare_cached(
        "SELECT c.id, c.name FROM collection_items ci JOIN collections c ON c.id=ci.collection_id
         WHERE ci.gallery_id=?1 ORDER BY c.name COLLATE NOCASE",
    )?;
    let rows = st.query_map([gallery], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
