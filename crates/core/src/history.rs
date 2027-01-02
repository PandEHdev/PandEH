//! Changes made by hand, kept with what it takes to take them back exactly: listed in
//! Tools → Undo and by `peh undo`. Deleting files is the one thing not kept (it can't be
//! taken back from here).
//!
//! Most entries hold the galleries' state from before the change (`capture`): what the
//! user and the lookup give a gallery, not its files. Undo puts that state back. An entry
//! can't be undone while a later one touching the same galleries stands (it would undo
//! that one too, unseen); undo the later one first.
//!
//! Each entry's `undo` is JSON:
//! - `restore`: galleries' earlier state (see `snapshot`).
//! - `collection`: a collection as it was (renamed or deleted); `drop_collection`: one created.
//! - `unignore`: pairs [a, b] to take off dupe_ignored; `untag`: internal tags [gallery, name]
//!   to clear; `undouble`: a gallery to take off doubles_ignored.
//! - `gallery_groups`: gallery groups as they were (groups::put_back).
//! - `carry`: data carried to a newer copy (versions::Carried), to take off it again.
//! - `files`: a change on disk the app reverses itself (a move, a rename, packing), before
//!   the rest is put back.

use crate::{dupes, internal, versions};
use anyhow::{bail, Result};
use rusqlite::types::ValueRef;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde_json::{json, Map, Value};

/// How many entries are kept unless the settings say otherwise ("undo_keep").
pub const KEEP: usize = 500;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: i64,
    pub at: i64,
    /// What kind of change: "tags", "rating", "collection", "lookup", "files", "not duplicates" …
    pub kind: String,
    pub summary: String,
    pub undone_at: Option<i64>,
}

fn id_list(ids: &[i64]) -> String {
    ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
}

fn record(conn: &Connection, kind: &str, summary: &str, ids: &[i64], undo: Value) -> Result<i64> {
    conn.execute(
        "INSERT INTO history(at, kind, summary, undo, ids) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            crate::now_ms(),
            kind,
            summary,
            undo.to_string(),
            id_list(ids)
        ],
    )?;
    let id = conn.last_insert_rowid();
    prune(conn)?;
    Ok(id)
}

/// Keep only the newest entries (setting "undo_keep", KEEP by default).
pub fn prune(conn: &Connection) -> Result<usize> {
    let keep = crate::db::get_setting(conn, "undo_keep")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(KEEP as i64)
        .max(1);
    Ok(conn.execute(
        "DELETE FROM history WHERE id NOT IN (SELECT id FROM history ORDER BY id DESC LIMIT ?1)",
        [keep],
    )?)
}

/// (entries, bytes they take).
pub fn size(conn: &Connection) -> Result<(usize, u64)> {
    Ok(conn.query_row("SELECT COUNT(*), COALESCE(SUM(length(undo) + length(summary) + length(ids)), 0) FROM history", [], |r| {
        Ok((r.get::<_, i64>(0)? as usize, r.get::<_, i64>(1)? as u64))
    })?)
}

/// The newest first.
pub fn list(conn: &Connection, limit: usize) -> Result<Vec<Entry>> {
    let mut st = conn.prepare(
        "SELECT id, at, kind, summary, undone_at FROM history ORDER BY id DESC LIMIT ?1",
    )?;
    let rows = st.query_map([limit as i64], |r| {
        Ok(Entry {
            id: r.get(0)?,
            at: r.get(1)?,
            kind: r.get(2)?,
            summary: r.get(3)?,
            undone_at: r.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

// ---- Galleries' state ----------------------------------------------------------------

/// The galleries columns a change by hand or a lookup sets (not those the scan reads from
/// the files).
const COLS: &[&str] = &[
    "display_title",
    "title_source",
    "cover_page",
    "last_read_at",
    "last_page",
    "read_count",
    "finished",
    "favorite",
    "rating",
    "source_url",
    "meta_site",
    "site_pages",
    "site_title",
    "site_title_jpn",
    "description",
    "user_comment",
];

/// Rows as JSON objects, column name → value.
fn rows_json(conn: &Connection, sql: &str, gid: i64) -> Result<Vec<Value>> {
    let mut st = conn.prepare_cached(sql)?;
    let names: Vec<String> = st.column_names().map(String::from).collect();
    let mut rows = st.query([gid])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let mut m = Map::new();
        for (i, name) in names.iter().enumerate() {
            let v = match r.get_ref(i)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(n) => json!(n),
                ValueRef::Real(f) => json!(f),
                ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
                ValueRef::Blob(_) => continue,
            };
            m.insert(name.clone(), v);
        }
        out.push(Value::Object(m));
    }
    Ok(out)
}

fn sql_value(v: &Value) -> rusqlite::types::Value {
    use rusqlite::types::Value as V;
    match v {
        Value::Null => V::Null,
        Value::Bool(b) => V::Integer(*b as i64),
        Value::Number(n) => n
            .as_i64()
            .map(V::Integer)
            .or_else(|| n.as_f64().map(V::Real))
            .unwrap_or(V::Null),
        Value::String(s) => V::Text(s.clone()),
        other => V::Text(other.to_string()),
    }
}

/// Insert JSON objects as rows of `table`.
fn insert_rows(conn: &Connection, table: &str, rows: &Value) -> Result<()> {
    for row in rows.as_array().into_iter().flatten() {
        let Some(m) = row.as_object() else { continue };
        let cols: Vec<&String> = m.keys().collect();
        let sql = format!(
            "INSERT OR REPLACE INTO {table}({}) VALUES ({})",
            cols.iter()
                .map(|c| c.as_str())
                .collect::<Vec<_>>()
                .join(","),
            (1..=cols.len())
                .map(|i| format!("?{i}"))
                .collect::<Vec<_>>()
                .join(",")
        );
        conn.execute(
            &sql,
            params_from_iter(cols.iter().map(|c| sql_value(&m[*c]))),
        )?;
    }
    Ok(())
}

/// One gallery's state: its columns above, tags, site links, collections, delete-queue
/// mark, lookup entries and version chain. None when it is not in the library.
fn snapshot(conn: &Connection, gid: i64) -> Result<Option<Value>> {
    let cols = rows_json(
        conn,
        &format!("SELECT {} FROM galleries WHERE id=?1", COLS.join(",")),
        gid,
    )?;
    let Some(cols) = cols.into_iter().next() else {
        return Ok(None);
    };
    Ok(Some(json!({
        "id": gid,
        "cols": cols,
        "tags": rows_json(conn, "SELECT t.namespace, t.name, gt.source, gt.site FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE gt.gallery_id=?1", gid)?,
        "sources": rows_json(conn, "SELECT gallery_id, url, site, added_at FROM gallery_sources WHERE gallery_id=?1", gid)?,
        "collections": rows_json(conn, "SELECT collection_id, gallery_id, position FROM collection_items WHERE gallery_id=?1", gid)?,
        "queued": rows_json(conn, "SELECT gallery_id, added_at, reason FROM delete_queue WHERE gallery_id=?1", gid)?,
        "lookup": rows_json(conn, "SELECT * FROM lookup_queue WHERE gallery_id=?1", gid)?,
        "chain": rows_json(conn, "SELECT * FROM gallery_chain WHERE gallery_id=?1", gid)?,
    })))
}

/// Put a gallery back as `snapshot` had it (when it is still in the library).
fn restore(conn: &Connection, s: &Value) -> Result<bool> {
    let Some(gid) = s["id"].as_i64() else {
        return Ok(false);
    };
    let here: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM galleries WHERE id=?1)",
        [gid],
        |r| r.get(0),
    )?;
    if !here {
        return Ok(false);
    }
    if let Some(m) = s["cols"].as_object() {
        let cols: Vec<&String> = m.keys().filter(|k| COLS.contains(&k.as_str())).collect();
        if !cols.is_empty() {
            let set = cols
                .iter()
                .enumerate()
                .map(|(i, c)| format!("{c}=?{}", i + 2))
                .collect::<Vec<_>>()
                .join(",");
            let mut values = vec![rusqlite::types::Value::Integer(gid)];
            values.extend(cols.iter().map(|c| sql_value(&m[*c])));
            conn.execute(
                &format!("UPDATE galleries SET {set} WHERE id=?1"),
                params_from_iter(values),
            )?;
        }
    }
    conn.execute("DELETE FROM gallery_tags WHERE gallery_id=?1", [gid])?;
    for t in s["tags"].as_array().into_iter().flatten() {
        let (ns, name) = (
            t["namespace"].as_str().unwrap_or(""),
            t["name"].as_str().unwrap_or(""),
        );
        conn.execute(
            "INSERT OR IGNORE INTO tags(namespace, name) VALUES (?1, ?2)",
            params![ns, name],
        )?;
        conn.execute(
            "INSERT OR IGNORE INTO gallery_tags(gallery_id, tag_id, source, site) SELECT ?1, id, ?4, ?5 FROM tags WHERE namespace=?2 AND name=?3",
            params![gid, ns, name, t["source"].as_i64().unwrap_or(1), t["site"].as_str().unwrap_or("")],
        )?;
    }
    conn.execute("DELETE FROM gallery_sources WHERE gallery_id=?1", [gid])?;
    insert_rows(conn, "gallery_sources", &s["sources"])?;
    conn.execute("DELETE FROM collection_items WHERE gallery_id=?1", [gid])?;
    let kept: Vec<Value> = s["collections"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| {
            c["collection_id"].as_i64().is_some_and(|cid| {
                conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM collections WHERE id=?1)",
                    [cid],
                    |r| r.get(0),
                )
                .unwrap_or(false)
            })
        })
        .cloned()
        .collect();
    insert_rows(conn, "collection_items", &Value::Array(kept))?;
    conn.execute("DELETE FROM delete_queue WHERE gallery_id=?1", [gid])?;
    insert_rows(conn, "delete_queue", &s["queued"])?;
    conn.execute("DELETE FROM lookup_queue WHERE gallery_id=?1", [gid])?;
    insert_rows(conn, "lookup_queue", &s["lookup"])?;
    conn.execute("DELETE FROM gallery_chain WHERE gallery_id=?1", [gid])?;
    insert_rows(conn, "gallery_chain", &s["chain"])?;
    Ok(true)
}

/// The state of these galleries now, to keep before changing them (then `record_change`).
pub fn capture(conn: &Connection, ids: &[i64]) -> Result<Value> {
    let mut snaps = Vec::new();
    for &gid in ids {
        if let Some(s) = snapshot(conn, gid)? {
            snaps.push(s);
        }
    }
    Ok(Value::Array(snaps))
}

/// A change to galleries, kept with their state from before it (`capture`).
pub fn record_change(
    conn: &Connection,
    kind: &str,
    summary: &str,
    ids: &[i64],
    before: Value,
) -> Result<i64> {
    record(conn, kind, summary, ids, json!({ "restore": before }))
}

/// Make a change to galleries by hand and keep it for undo: their state is captured just
/// before `f` runs, on the same connection (so changes queued one after another each keep
/// the state the one before left).
pub fn change<T>(
    conn: &Connection,
    kind: &str,
    summary: &str,
    ids: &[i64],
    f: impl FnOnce(&Connection) -> Result<T>,
) -> Result<T> {
    let before = capture(conn, ids)?;
    // Written first: stopped between the two, there is an entry that undoes nothing rather
    // than a change that can't be undone.
    let entry = record_change(conn, kind, summary, ids, before)?;
    let out = f(conn);
    if out.is_err() {
        conn.execute("DELETE FROM history WHERE id=?1", [entry])?;
    }
    out
}

/// As change, for changes that need the connection mutably (their own transaction).
pub fn change_mut<T>(
    conn: &mut Connection,
    kind: &str,
    summary: &str,
    ids: &[i64],
    f: impl FnOnce(&mut Connection) -> Result<T>,
) -> Result<T> {
    let before = capture(conn, ids)?;
    let entry = record_change(conn, kind, summary, ids, before)?;
    let out = f(conn);
    if out.is_err() {
        conn.execute("DELETE FROM history WHERE id=?1", [entry])?;
    }
    out
}

/// `change` for many: `each` is done for every one of `items` in steps (db::in_steps), as one
/// entry to undo. Everything's state is captured first, without keeping anyone from writing,
/// and the entry is written before the changes, so a change cut short can still be undone.
pub fn change_steps<T>(
    conn: &Connection,
    kind: &str,
    summary: &str,
    ids: &[i64],
    items: &[T],
    each: impl FnMut(&Connection, &T) -> Result<()>,
) -> Result<crate::db::Steps> {
    let before = {
        // One look at the database rather than seven for each gallery.
        let _reading = conn
            .is_autocommit()
            .then(|| conn.unchecked_transaction())
            .transpose()?;
        capture(conn, ids)?
    };
    let entry = record_change(conn, kind, summary, ids, before)?;
    let steps = crate::db::in_steps(conn, items, each)?;
    if steps.done == 0 {
        // Nothing changed: nothing to undo.
        conn.execute("DELETE FROM history WHERE id=?1", [entry])?;
    }
    Ok(steps)
}

/// The galleries' folder names, for a summary that names each.
pub fn names(conn: &Connection, ids: &[i64]) -> String {
    let name = |g: &i64| -> String {
        conn.prepare_cached("SELECT folder_name FROM galleries WHERE id=?1")
            .and_then(|mut st| st.query_row([g], |r| r.get(0)))
            .unwrap_or_else(|_| format!("gallery #{g} (no longer in the library)"))
    };
    ids.iter().map(name).collect::<Vec<_>>().join(" / ")
}

/// "<folder name>" for one gallery, "<n> galleries" for more: for summaries.
pub fn what(conn: &Connection, ids: &[i64]) -> String {
    match ids {
        [one] => conn
            .query_row(
                "SELECT folder_name FROM galleries WHERE id=?1",
                [one],
                |r| r.get(0),
            )
            .unwrap_or_else(|_| format!("gallery #{one}")),
        many => format!("{} galleries", many.len()),
    }
}

/// As `record_change`, for a change on disk too: `files` says how the app reverses it.
pub fn record_files(
    conn: &Connection,
    summary: &str,
    ids: &[i64],
    before: Value,
    files: Value,
) -> Result<i64> {
    record(
        conn,
        "files",
        summary,
        ids,
        json!({ "restore": before, "files": files }),
    )
}

/// The entries of files being changed right now, by this program, each with its database: not
/// to be undone meanwhile.
static UNDERWAY: std::sync::Mutex<Vec<(String, i64)>> = std::sync::Mutex::new(Vec::new());

fn underway_key(conn: &Connection, entry: i64) -> (String, i64) {
    (conn.path().unwrap_or_default().to_string(), entry)
}

/// A long change to files on disk, kept from before its first file: stopped or cut short, what
/// it did so far can still be undone. `finish` writes down what was done in the end.
pub struct Underway {
    entry: i64,
    key: (String, i64),
}

/// `files` says how to reverse all that is planned; undoing passes over what was not done.
pub fn begin_files(
    conn: &Connection,
    summary: &str,
    ids: &[i64],
    files: Value,
) -> Result<Underway> {
    let entry = record_files(conn, summary, ids, json!([]), files)?;
    let key = underway_key(conn, entry);
    UNDERWAY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(key.clone());
    Ok(Underway { entry, key })
}

impl Underway {
    /// What was really done: the entry says so from now on, or goes if that is nothing.
    pub fn finish(self, conn: &Connection, summary: &str, ids: &[i64], files: Value) -> Result<()> {
        if ids.is_empty() {
            conn.execute("DELETE FROM history WHERE id=?1", [self.entry])?;
        } else {
            let kept = conn.execute(
                "UPDATE history SET summary=?2, ids=?3, undo=?4 WHERE id=?1",
                params![
                    self.entry,
                    summary,
                    id_list(ids),
                    json!({ "restore": [], "files": files }).to_string()
                ],
            )?;
            if kept == 0 {
                // Pushed out of the history by all that was changed meanwhile.
                record_files(conn, summary, ids, json!([]), files)?;
            }
        }
        Ok(())
    }
}

impl Drop for Underway {
    fn drop(&mut self) {
        UNDERWAY
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|e| *e != self.key);
    }
}

/// A collection as it is now: to keep before renaming or deleting it.
pub fn capture_collection(conn: &Connection, cid: i64) -> Result<Value> {
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT name, created_at FROM collections WHERE id=?1",
            [cid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((name, created_at)) = row else {
        return Ok(Value::Null);
    };
    let items = {
        let mut st = conn
            .prepare("SELECT gallery_id, position FROM collection_items WHERE collection_id=?1")?;
        let rows = st.query_map([cid], |r| {
            Ok(json!([r.get::<_, i64>(0)?, r.get::<_, i64>(1)?]))
        })?;
        rows.collect::<rusqlite::Result<Vec<Value>>>()?
    };
    Ok(json!({ "id": cid, "name": name, "created_at": created_at, "items": items }))
}

/// A collection renamed or deleted (`before`: capture_collection), or created (`before` Null,
/// `cid` the new one).
pub fn record_collection(conn: &Connection, summary: &str, cid: i64, before: Value) -> Result<i64> {
    let undo = if before.is_null() {
        json!({ "drop_collection": cid })
    } else {
        json!({ "collection": before })
    };
    record(conn, "collection", summary, &[], undo)
}

// ---- Dupe Checker decisions ---------------------------------------------------------

fn pairs_of(ids: &[i64]) -> Vec<(i64, i64)> {
    let mut out = Vec::new();
    for (i, a) in ids.iter().enumerate() {
        for b in &ids[i + 1..] {
            out.push((*a.min(b), *a.max(b)));
        }
    }
    out
}

fn ignored(conn: &Connection, pair: (i64, i64)) -> Result<bool> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM dupe_ignored WHERE a=?1 AND b=?2")?
        .exists(params![pair.0, pair.1])?)
}

/// The kept duplicate groups any of these galleries is in, whole: `dupes::ignore` drops them,
/// and undoing that puts them back in the list without another search.
fn dupe_groups_of(conn: &Connection, ids: &[i64]) -> Result<Vec<Value>> {
    let mut nos = std::collections::BTreeSet::new();
    let mut st = conn.prepare_cached("SELECT group_no FROM dupe_groups WHERE gallery_id=?1")?;
    for id in ids {
        for no in st.query_map([id], |r| r.get::<_, i64>(0))? {
            nos.insert(no?);
        }
    }
    let mut st = conn.prepare_cached(
        "SELECT gallery_id, fingerprint, exact, score, reasons, found_at FROM dupe_groups WHERE group_no=?1",
    )?;
    let mut out = Vec::new();
    for no in nos {
        let rows = st.query_map([no], |r| {
            Ok(json!([
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, bool>(2)?,
                r.get::<_, f64>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?
            ]))
        })?;
        out.push(Value::Array(rows.collect::<rusqlite::Result<_>>()?));
    }
    Ok(out)
}

/// Put such a group back, unless a search since has found those galleries together again.
fn put_back_group(conn: &Connection, group: &Value) -> Result<()> {
    let members = group.as_array().map_or(&[][..], |a| a);
    let mut together: std::collections::HashMap<i64, usize> = Default::default();
    let mut st = conn.prepare_cached("SELECT group_no FROM dupe_groups WHERE gallery_id=?1")?;
    for m in members {
        for no in st.query_map([m[0].as_i64()], |r| r.get::<_, i64>(0))? {
            let n = together.entry(no?).or_default();
            *n += 1;
            if *n > 1 {
                return Ok(());
            }
        }
    }
    let no: i64 = conn.query_row(
        "SELECT COALESCE(MAX(group_no), 0) + 1 FROM dupe_groups",
        [],
        |r| r.get(0),
    )?;
    for m in members {
        // One gone from the library since stays out of it.
        conn.execute(
            "INSERT OR IGNORE INTO dupe_groups(group_no, gallery_id, fingerprint, exact, score, reasons, found_at)
             SELECT ?1, id, ?3, ?4, ?5, ?6, ?7 FROM galleries WHERE id=?2",
            params![
                no,
                m[0].as_i64(),
                m[1].as_str().unwrap_or(""),
                m[2].as_bool().unwrap_or(false),
                m[3].as_f64().unwrap_or(0.0),
                m[4].as_str().unwrap_or(""),
                m[5].as_i64().unwrap_or(0)
            ],
        )?;
    }
    Ok(())
}

/// "Not duplicates" (`kind` "not duplicates") or "Not versions" ("not versions"): these
/// galleries are never paired again. Recorded with the pairs that were new.
pub fn not_related(conn: &Connection, kind: &str, ids: &[i64], summary: &str) -> Result<i64> {
    let mut new = Vec::new();
    for pair in pairs_of(ids) {
        if !ignored(conn, pair)? {
            new.push(json!([pair.0, pair.1]));
        }
    }
    let groups = dupe_groups_of(conn, ids)?;
    dupes::ignore(conn, ids)?;
    record(
        conn,
        kind,
        summary,
        ids,
        json!({ "unignore": new, "groups": groups }),
    )
}

/// "Mark as chapter": `chapter` is marked internal:in a compilation and no longer paired with
/// `compilation`. Nothing else changes.
pub fn mark_chapter(
    conn: &Connection,
    chapter: i64,
    compilation: i64,
    summary: &str,
) -> Result<i64> {
    let pair = (chapter.min(compilation), chapter.max(compilation));
    let unignore = if ignored(conn, pair)? {
        vec![]
    } else {
        vec![json!([pair.0, pair.1])]
    };
    let untag = if internal::has(conn, chapter, internal::IN_COMPILATION)? {
        vec![]
    } else {
        vec![json!([chapter, internal::IN_COMPILATION])]
    };
    let groups = dupe_groups_of(conn, &[chapter, compilation])?;
    dupes::ignore(conn, &[chapter, compilation])?;
    internal::set(conn, chapter, internal::IN_COMPILATION, true)?;
    record(
        conn,
        "chapter",
        summary,
        &[chapter, compilation],
        json!({ "unignore": unignore, "untag": untag, "groups": groups }),
    )
}

/// A change to gallery groups (crate::groups).
pub(crate) fn record_groups(
    conn: &Connection,
    summary: &str,
    ids: &[i64],
    undo: Value,
) -> Result<i64> {
    record(conn, "group", summary, ids, undo)
}

/// "Not doubled" on a gallery in Doubled pages.
pub fn not_doubled(conn: &Connection, gallery_id: i64, summary: &str) -> Result<i64> {
    crate::doubles::ignore(conn, gallery_id)?;
    record(
        conn,
        "not doubled",
        summary,
        &[gallery_id],
        json!({ "undouble": gallery_id }),
    )
}

/// "Use the newer one", after versions::carry_over: `queued` when the older copy was then
/// put in the delete queue (and was not there before).
pub fn record_carry(
    conn: &Connection,
    older: i64,
    newer: i64,
    done: &versions::Carried,
    queued: bool,
    summary: &str,
) -> Result<i64> {
    let b = &done.before;
    record(
        conn,
        "carried over",
        summary,
        &[older, newer],
        json!({ "carry": {
            "older": older,
            "newer": newer,
            "tags": done.tags_added,
            "collections": done.collections_added,
            "links": done.links_added,
            "in_group": done.in_group,
            "before": { "rating": b.rating, "favorite": b.favorite, "title": b.title, "title_source": b.title_source,
                        "last_page": b.last_page, "last_read_at": b.last_read_at, "read_count": b.read_count, "carried_over": b.carried_over, "comment": b.comment },
            "queued": queued,
        }}),
    )
}

// ---- Undo -----------------------------------------------------------------------------

/// What the app must reverse on disk before `undo` (a move, a rename, packing), if anything.
pub fn files_of(conn: &Connection, id: i64) -> Result<Option<Value>> {
    let undo: Option<String> = conn
        .query_row(
            "SELECT undo FROM history WHERE id=?1 AND undone_at IS NULL",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(undo
        .and_then(|u| serde_json::from_str::<Value>(&u).ok())
        .map(|v| v["files"].clone())
        .filter(|f| !f.is_null()))
}

/// A later change, not undone, to any of the same galleries: it has to be undone first.
/// "Renamed X to X": kept before 0.10.5 when Rename was pressed on an unchanged name. Nothing
/// happened, yet the entry stopped older changes to that gallery from being undone.
fn renamed_to_itself(summary: &str) -> bool {
    let Some(rest) = summary.strip_prefix("Renamed ") else {
        return false;
    };
    let half = rest.len().saturating_sub(4) / 2;
    rest.len() >= 4
        && (rest.len() - 4) % 2 == 0
        && rest.is_char_boundary(half)
        && rest.is_char_boundary(half + 4)
        && &rest[half..half + 4] == " to "
        && rest[..half] == rest[half + 4..]
}

/// Remove those entries (once). Returns how many went.
pub fn drop_renames_to_itself(conn: &Connection) -> Result<usize> {
    let ids: Vec<i64> = {
        let mut st = conn.prepare(
            "SELECT id, summary FROM history WHERE kind='files' AND summary LIKE 'Renamed %'",
        )?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        rows.filter_map(|r| r.ok())
            .filter(|(_, s)| renamed_to_itself(s))
            .map(|(id, _)| id)
            .collect()
    };
    for id in &ids {
        conn.execute("DELETE FROM history WHERE id=?1", [id])?;
    }
    Ok(ids.len())
}

fn later_change(conn: &Connection, id: i64, ids: &str) -> Result<Option<String>> {
    let mine: std::collections::HashSet<&str> = ids.split(',').filter(|s| !s.is_empty()).collect();
    if mine.is_empty() {
        return Ok(None);
    }
    let mut st = conn.prepare("SELECT summary, ids FROM history WHERE id>?1 AND undone_at IS NULL AND ids<>'' ORDER BY id")?;
    let rows = st.query_map([id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (summary, theirs) = row?;
        if theirs.split(',').any(|g| mine.contains(g)) {
            return Ok(Some(summary));
        }
    }
    Ok(None)
}

/// Changes PandEH makes by itself while a download comes in start with this.
pub const CARRIED_BY_DOWNLOAD: &str = "Newer version downloaded, yours carried over";

/// Make changes PandEH wasn't asked for: what `f` keeps for undo is marked so, and
/// `last_by_hand` passes over it.
pub fn by_itself<T>(conn: &Connection, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
    let before: i64 =
        conn.query_row("SELECT COALESCE(MAX(id), 0) FROM history", [], |r| r.get(0))?;
    let out = f(conn)?;
    conn.execute(
        "UPDATE history SET undo=json_set(undo, '$.by_itself', json('true')) WHERE id>?1",
        [before],
    )?;
    Ok(out)
}

/// The newest change made by hand that still stands: what the Undo key takes back.
#[derive(Clone, Debug, PartialEq)]
pub struct Last {
    pub id: i64,
    pub at: i64,
    pub summary: String,
    /// How many galleries it was made to.
    pub galleries: usize,
    /// Undoing it moves or renames files.
    pub files: bool,
}

pub fn last_by_hand(conn: &Connection) -> Result<Option<Last>> {
    Ok(conn
        .query_row(
            "SELECT id, at, summary, ids, COALESCE(json_type(undo, '$.files'), 'null')<>'null' FROM history
              WHERE undone_at IS NULL AND substr(summary, 1, length(?1))<>?1 AND json_extract(undo, '$.by_itself') IS NULL
              ORDER BY id DESC LIMIT 1",
            [CARRIED_BY_DOWNLOAD],
            |r| {
                Ok(Last {
                    id: r.get(0)?,
                    at: r.get(1)?,
                    summary: r.get(2)?,
                    galleries: r.get::<_, String>(3)?.split(',').filter(|s| !s.is_empty()).count(),
                    files: r.get(4)?,
                })
            },
        )
        .optional()?)
}

/// Take a change back (after the app reversed its `files_of`, if any). Returns what was
/// done, for the status bar.
pub fn undo(conn: &mut Connection, id: i64) -> Result<String> {
    let row: Option<(String, String, Option<i64>, String)> = conn
        .query_row(
            "SELECT summary, undo, undone_at, ids FROM history WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((summary, undo, undone, ids)) = row else {
        bail!("no such entry ({id})")
    };
    if undone.is_some() {
        bail!("already undone: {summary}");
    }
    if UNDERWAY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&underway_key(conn, id))
    {
        bail!("it is still going on: stop it first ({summary})");
    }
    if let Some(later) = later_change(conn, id, &ids)? {
        bail!("a later change to the same galleries has to be undone first: {later}");
    }
    let v: Value = serde_json::from_str(&undo)?;
    // Files first (moved, renamed or packed back); the index is then brought up to date.
    if !v["files"].is_null() {
        undo_files(conn, &v["files"])?;
    }
    let mut notes: Vec<&str> = Vec::new();
    let mut gone = 0;
    // In steps: a change can hold the whole library. Putting a gallery back twice does no
    // harm, so if this is cut short the change is simply undone again.
    let before = v["restore"].as_array().map_or(&[][..], |a| a);
    let steps = crate::db::in_steps(conn, before, |c, s| {
        if !restore(c, s)? {
            gone += 1;
        }
        Ok(())
    })?;
    if let Some(why) = steps.why {
        bail!(
            "{} galleries could not be put back ({why}); the rest are, and Undo can be tried again",
            steps.failed
        );
    }
    let tx = conn.transaction()?;
    if gone > 0 {
        notes.push("some galleries are no longer in the library");
    }
    if let Some(c) = v["collection"].as_object() {
        let cid = c["id"].as_i64().unwrap_or(0);
        tx.execute(
            "INSERT INTO collections(id, name, created_at) VALUES (?1, ?2, ?3) ON CONFLICT(id) DO UPDATE SET name=?2",
            params![cid, c["name"].as_str().unwrap_or(""), c["created_at"].as_i64().unwrap_or(0)],
        )?;
        tx.execute("DELETE FROM collection_items WHERE collection_id=?1", [cid])?;
        for item in c["items"].as_array().into_iter().flatten() {
            tx.execute(
                "INSERT OR IGNORE INTO collection_items(collection_id, gallery_id, position) SELECT ?1, id, ?3 FROM galleries WHERE id=?2",
                params![cid, item[0].as_i64(), item[1].as_i64()],
            )?;
        }
    }
    if let Some(cid) = v["drop_collection"].as_i64() {
        tx.execute("DELETE FROM collections WHERE id=?1", [cid])?;
    }
    for p in v["unignore"].as_array().into_iter().flatten() {
        tx.execute(
            "DELETE FROM dupe_ignored WHERE a=?1 AND b=?2",
            params![p[0].as_i64(), p[1].as_i64()],
        )?;
    }
    for g in v["groups"].as_array().into_iter().flatten() {
        put_back_group(&tx, g)?;
    }
    for t in v["untag"].as_array().into_iter().flatten() {
        if let (Some(gid), Some(name)) = (t[0].as_i64(), t[1].as_str()) {
            internal::set(&tx, gid, name, false)?;
        }
    }
    if let Some(gid) = v["undouble"].as_i64() {
        tx.execute("DELETE FROM doubles_ignored WHERE gallery_id=?1", [gid])?;
    }
    crate::groups::put_back(&tx, &v["gallery_groups"])?;
    let c = &v["carry"];
    if let Some(newer) = c["newer"].as_i64() {
        let here: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM galleries WHERE id=?1)",
            [newer],
            |r| r.get(0),
        )?;
        if !here {
            bail!("the newer copy is no longer in the library, so there is nothing to take back");
        }
        for t in c["tags"].as_array().into_iter().flatten() {
            tx.execute(
                "DELETE FROM gallery_tags WHERE gallery_id=?1 AND tag_id=(SELECT id FROM tags WHERE namespace=?2 AND name=?3)",
                params![newer, t[0].as_str(), t[1].as_str()],
            )?;
        }
        for col in c["collections"].as_array().into_iter().flatten() {
            tx.execute(
                "DELETE FROM collection_items WHERE gallery_id=?1 AND collection_id=?2",
                params![newer, col.as_i64()],
            )?;
        }
        for url in c["links"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            crate::db::remove_source(&tx, newer, url)?;
        }
        if let Some(older) = c["older"].as_i64().filter(|_| c["in_group"] == true) {
            crate::groups::give_back(&tx, older, newer)?;
        }
        let b = &c["before"];
        tx.execute(
            "UPDATE galleries SET rating=?2, favorite=?3, display_title=?4, title_source=?5, last_page=?6, last_read_at=?7, read_count=?8 WHERE id=?1",
            params![
                newer,
                b["rating"].as_f64().unwrap_or(0.0),
                b["favorite"].as_i64().unwrap_or(0),
                b["title"].as_str().unwrap_or(""),
                b["title_source"].as_i64().unwrap_or(0),
                b["last_page"].as_i64().unwrap_or(0),
                b["last_read_at"].as_i64(),
                b["read_count"].as_i64().unwrap_or(0)
            ],
        )?;
        // The newer copy's own comment back (entries from before comments were kept have none).
        if let Some(c) = b["comment"].as_str() {
            tx.execute(
                "UPDATE galleries SET user_comment=?2 WHERE id=?1",
                params![newer, c],
            )?;
        }
        if !b["carried_over"].as_bool().unwrap_or(false) {
            internal::set(&tx, newer, internal::CARRIED_OVER, false)?;
        }
        if c["queued"].as_bool().unwrap_or(false) {
            if let Some(older) = c["older"].as_i64() {
                let still: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM galleries WHERE id=?1 AND missing=0)",
                    [older],
                    |r| r.get(0),
                )?;
                if still {
                    crate::trash::unqueue(&tx, older)?;
                } else {
                    notes.push(
                        "the older copy was deleted already, so it can't come back from here",
                    );
                }
            }
        }
    }
    tx.execute(
        "UPDATE history SET undone_at=?2 WHERE id=?1",
        params![id, crate::now_ms()],
    )?;
    tx.commit()?;
    let mut msg = format!("Undone: {summary}");
    if !notes.is_empty() {
        msg.push_str(&format!(" ({})", notes.join("; ")));
    }
    Ok(msg)
}

/// Reverse a change on disk: galleries moved back where they were, renamed back, a bulk
/// rename put back, packed ones unpacked and unpacked ones packed again, pages numbered inside
/// their archive named as before. Then a scan
/// brings the index up to date.
fn undo_files(conn: &mut Connection, files: &Value) -> Result<()> {
    let roots: std::collections::HashMap<i64, std::path::PathBuf> = crate::db::list_roots(conn)?
        .into_iter()
        .map(|r| (r.id, std::path::PathBuf::from(r.path)))
        .collect();
    let mut failed = Vec::new();
    for m in files["move"].as_array().into_iter().flatten() {
        if let (Some(gid), Some(root), Some(rel)) = (m[0].as_i64(), m[1].as_i64(), m[2].as_str()) {
            if let Err(e) = crate::inbox::move_gallery(conn, gid, root, rel) {
                failed.push(format!("{e:#}"));
            }
        }
    }
    // Put in the delete queue by the change (an older version set aside by a move).
    for gid in files["unqueue"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
    {
        crate::trash::unqueue(conn, gid)?;
    }
    if let (Some(gid), Some(stem)) = (files["rename"][0].as_i64(), files["rename"][1].as_str()) {
        crate::rename::rename_gallery(conn, gid, stem)?;
    }
    if let Some(batch) = files["rename_batch"].as_i64() {
        let o = crate::rename::undo_batch(conn, batch)?;
        failed.extend(o.failed.into_iter().map(|(n, why)| format!("{n}: {why}")));
    }
    let mut packed = false;
    for p in files["pack"].as_array().into_iter().flatten() {
        let (Some(gid), Some(how)) = (p[0].as_i64(), p[1].as_str()) else {
            continue;
        };
        let Ok(Some(g)) = crate::query::gallery(conn, gid) else {
            continue;
        };
        let Some(root) = roots.get(&g.root_id) else {
            failed.push(format!("{}: its folder is offline", g.folder_name));
            continue;
        };
        // Never got to, in a run that was cut short: it is as it was.
        if (how == "unpack") == (g.kind == crate::scan::KIND_FOLDER) {
            continue;
        }
        let done = if how == "unpack" {
            crate::pack::unpack(root, &g.path)
        } else {
            crate::pack::pack_as(root, &g.path, how)
        };
        match done {
            Ok(rel) => {
                packed = true;
                // The scan below does it otherwise.
                let _ = crate::scan::repacked(conn, gid, root, &rel);
            }
            Err(e) => failed.push(format!("{}: {e:#}", g.folder_name)),
        }
    }
    for gid in files["page_names"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
    {
        let Ok(Some(g)) = crate::query::gallery(conn, gid) else {
            continue;
        };
        let done = match roots.get(&g.root_id) {
            Some(root) => crate::order::unnumber_pages(conn, gid, root).map(|_| ()),
            None => Err(anyhow::anyhow!("its folder is offline")),
        };
        if let Err(e) = done {
            failed.push(format!("{}: {e:#}", g.folder_name));
        }
    }
    if packed {
        crate::scan::scan_all(conn, &Default::default(), &Default::default())?;
    }
    if let Some(first) = failed.first() {
        bail!("{} could not be put back, first: {first}", failed.len());
    }
    Ok(())
}

/// Every pair marked "not duplicates" or "not versions", including those from before the
/// history was kept: (a, b), each a gallery id (one may no longer be in the library).
pub fn ignored_pairs(conn: &Connection) -> Result<Vec<(i64, i64)>> {
    let mut st = conn.prepare("SELECT a, b FROM dupe_ignored ORDER BY a, b")?;
    let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Pair two galleries again (one of ignored_pairs).
pub fn unignore(conn: &Connection, a: i64, b: i64) -> Result<bool> {
    Ok(conn.execute(
        "DELETE FROM dupe_ignored WHERE a=?1 AND b=?2",
        params![a.min(b), a.max(b)],
    )? > 0)
}

/// The galleries these changes were made to, each once (Tools → Undo's "Select in the library").
pub fn galleries_of(conn: &Connection, ids: &[i64]) -> Result<Vec<i64>> {
    let mut out: Vec<i64> = Vec::new();
    let mut st = conn.prepare_cached("SELECT ids FROM history WHERE id=?1")?;
    for id in ids {
        let list: Option<String> = st.query_row([id], |r| r.get(0)).optional()?;
        for g in list
            .unwrap_or_default()
            .split(',')
            .filter_map(|s| s.trim().parse::<i64>().ok())
        {
            if !out.contains(&g) {
                out.push(g);
            }
        }
    }
    Ok(out)
}
