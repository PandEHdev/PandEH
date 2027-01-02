//! Newer versions of a gallery in the library: an ongoing work downloaded
//! again holds (nearly) every file of the old download plus new ones. Found
//! from the page names and sizes the index already has; no image is read.
//! The user's data can then be carried from the old copy to the new one.

use crate::tags;
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

/// Share of the older copy's files the newer one must hold (a few pages
/// re-encoded or swapped in a re-zip are allowed for).
const SHARED: f64 = 0.9;
/// Galleries with fewer pages are not compared: too little to go on.
const MIN_PAGES: usize = 3;
/// A file found in more galleries than this (a group's credits page) says nothing.
const COMMON: usize = 40;

#[derive(Clone, Debug, PartialEq)]
pub struct Version {
    pub older: i64,
    pub newer: i64,
    /// Pages of the older copy also in the newer one.
    pub shared: usize,
    pub older_pages: usize,
    pub newer_pages: usize,
    /// The older copy is no longer on disk (replaced under another name).
    pub older_missing: bool,
    /// The bigger gallery has at least twice the pages: most likely a compilation (a
    /// tankoubon) holding this chapter, not a newer version of it.
    pub contained: bool,
    /// Found by the pages' contents (renamed files), not their names and sizes.
    pub by_content: bool,
}

/// A bigger gallery with at least this many times the pages holds the smaller one
/// (a chapter in a compilation) rather than being a newer version of it.
pub const CONTAINED: usize = 2;

/// A page's identity across galleries: its file name (without folders inside
/// an archive, ignoring case) and size.
fn page_key(filename: &str, size: i64) -> u64 {
    let base = filename
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(filename)
        .to_lowercase();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    base.hash(&mut h);
    size.hash(&mut h);
    h.finish()
}

/// Every older/newer pair in the library, or only those involving `only`.
/// The newer copy must be on disk; the older may be missing (its data is
/// still in the index). Pairs marked "not duplicates" are left out.
pub fn find(conn: &Connection, only: Option<&[i64]>) -> Result<Vec<Version>> {
    let mut pages: HashMap<i64, HashSet<u64>> = HashMap::new();
    {
        let mut st = conn.prepare("SELECT gallery_id, filename, size_bytes FROM pages")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            pages
                .entry(r.get(0)?)
                .or_default()
                .insert(page_key(&r.get::<_, String>(1)?, r.get(2)?));
        }
    }
    let missing: HashSet<i64> = {
        let mut st = conn.prepare("SELECT id FROM galleries WHERE missing=1")?;
        let rows = st.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let ignored = crate::dupes::not_paired(conn)?;
    let only: Option<HashSet<i64>> = only.map(|ids| ids.iter().copied().collect());

    // Which galleries hold each page.
    let mut holders: HashMap<u64, Vec<i64>> = HashMap::new();
    for (&gid, keys) in &pages {
        for &k in keys {
            holders.entry(k).or_default().push(gid);
        }
    }

    let mut out = Vec::new();
    for (&older, keys) in &pages {
        if keys.len() < MIN_PAGES {
            continue;
        }
        let mut overlap: HashMap<i64, usize> = HashMap::new();
        for k in keys {
            let Some(hs) = holders.get(k) else { continue };
            if hs.len() > COMMON {
                continue;
            }
            for &h in hs {
                if h != older {
                    *overlap.entry(h).or_default() += 1;
                }
            }
        }
        for (newer, shared) in overlap {
            let newer_pages = pages.get(&newer).map_or(0, HashSet::len);
            let enough = shared as f64 >= SHARED * keys.len() as f64;
            if !enough
                || newer_pages <= keys.len()
                || missing.contains(&newer)
                || ignored.contains(&(older.min(newer), older.max(newer)))
            {
                continue;
            }
            if only
                .as_ref()
                .is_some_and(|o| !o.contains(&older) && !o.contains(&newer))
            {
                continue;
            }
            out.push(Version {
                older,
                newer,
                shared,
                older_pages: keys.len(),
                newer_pages,
                older_missing: missing.contains(&older),
                contained: newer_pages >= CONTAINED * keys.len(),
                by_content: false,
            });
        }
    }
    // A chain (v1 < v2 < v3) pairs each copy only with the next one up: v1 with v2, not v3.
    let mut closest: HashMap<i64, usize> = HashMap::new();
    for v in &out {
        let e = closest.entry(v.older).or_insert(v.newer_pages);
        *e = (*e).min(v.newer_pages);
    }
    out.retain(|v| closest.get(&v.older) == Some(&v.newer_pages));
    out.sort_by_key(|v| (v.newer, v.older));
    Ok(out)
}

/// Each older copy paired with the newest copy of its work here, rather than with the next one
/// up: `find`'s pairs v1 → v2 → v3 become v1 → v3 and v2 → v3, so that all the copies a newest
/// one replaces can be settled together. One pair for each older copy, and the pairs of one
/// newest copy stand together, fewest pages first.
///
/// A copy is only paired further up when that one still holds (nearly) all of its pages. One
/// said not to be a version of the newest is left out. And a copy with the same title but for
/// its chapters ("Title Ch. 1-2" in "Title Ch. 1-8") is an older version however many pages
/// were added since, not a chapter in a compilation.
pub fn to_newest(conn: &Connection, pairs: Vec<Version>) -> Result<Vec<Version>> {
    let mut titles: HashMap<i64, String> = HashMap::new();
    for id in pairs.iter().flat_map(|v| [v.older, v.newer]) {
        if let std::collections::hash_map::Entry::Vacant(e) = titles.entry(id) {
            let title: Option<String> = conn
                .prepare_cached("SELECT display_title FROM galleries WHERE id=?1")?
                .query_row([id], |r| r.get(0))
                .optional()?;
            e.insert(title.unwrap_or_default());
        }
    }
    // The next copy up of each: the smallest that holds it (the first of two as big).
    let mut next: HashMap<i64, Version> = HashMap::new();
    for mut v in pairs {
        v.contained &= !crate::natsort::same_series(&titles[&v.older], &titles[&v.newer]);
        match next.get(&v.older) {
            Some(n) if (n.newer_pages, n.newer) <= (v.newer_pages, v.newer) => {}
            _ => {
                next.insert(v.older, v);
            }
        }
    }
    let mut keys: HashMap<i64, HashSet<u64>> = HashMap::new();
    let mut out = Vec::new();
    for direct in next.values() {
        let mut v = direct.clone();
        // Every page of each copy is in the next: then they are in the last one too.
        let mut whole = v.shared == v.older_pages;
        // Up through newer versions only: what holds a chapter isn't a version of it. Each has
        // more pages than the one before, so this ends.
        let mut at = v.newer;
        while let Some(up) = next.get(&at).filter(|u| !u.contained) {
            at = up.newer;
            whole &= up.shared == up.older_pages;
            let shared = if whole {
                v.older_pages
            } else {
                for id in [v.older, at] {
                    if let std::collections::hash_map::Entry::Vacant(e) = keys.entry(id) {
                        e.insert(page_keys(conn, id)?);
                    }
                }
                keys[&v.older].intersection(&keys[&at]).count()
            };
            if (shared as f64) < SHARED * v.older_pages as f64 {
                continue;
            }
            v.newer = at;
            v.shared = shared;
            v.newer_pages = up.newer_pages;
        }
        if !crate::dupes::is_not_paired(conn, v.older, v.newer)? {
            out.push(v);
        }
    }
    out.sort_by_key(|v| (v.newer, v.contained, v.older_pages, v.older));
    Ok(out)
}

/// A gallery's pages as `find` compares them.
fn page_keys(conn: &Connection, id: i64) -> Result<HashSet<u64>> {
    let mut st =
        conn.prepare_cached("SELECT filename, size_bytes FROM pages WHERE gallery_id=?1")?;
    let rows = st.query_map([id], |r| {
        Ok(page_key(&r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// What carrying over did.
#[derive(Debug, Default, PartialEq)]
pub struct Carried {
    pub tags: usize,
    pub collections: usize,
    pub links: usize,
    /// The page the reader continues on in the newer copy, if the older was read.
    pub page: Option<i64>,
    /// What was added, exactly, and what the newer copy had before (history::record_carry).
    pub tags_added: Vec<(String, String)>,
    pub collections_added: Vec<i64>,
    pub links_added: Vec<String>,
    /// It took the older copy's place in its gallery group.
    pub in_group: bool,
    pub before: Before,
}

/// The newer copy's own data before carrying over.
#[derive(Debug, Default, PartialEq, Clone)]
pub struct Before {
    pub rating: f64,
    pub favorite: i64,
    pub title: String,
    pub title_source: i64,
    pub last_page: i64,
    pub last_read_at: Option<i64>,
    pub read_count: i64,
    pub carried_over: bool,
    /// Your comment on the newer copy ("" none).
    pub comment: String,
}

/// Give the newer copy what the user gave the older: rating, favorite, tags,
/// an edited title, collections (at the same place), source links and reading
/// progress (by page file name, so it continues where it left off; a finished
/// older copy continues at its last page, before the new ones). The older copy
/// itself is not touched.
pub fn carry_over(conn: &Connection, older: i64, newer: i64) -> Result<Carried> {
    carry(conn, older, newer, false)
}

/// `carry_over`, or the other way round (`back`): an older copy is kept, and gets what is the
/// user's on a newer one. Not its site links, which are to a version this copy isn't: linked
/// to it, PandEH would take it for the newest. Read past its end, it continues at its last page.
fn carry(conn: &Connection, older: i64, newer: i64, back: bool) -> Result<Carried> {
    // Unchecked: called with a shared connection too (a newer version just downloaded).
    // Inside another transaction (many at once: db::in_steps) it is part of that one.
    let own = conn
        .is_autocommit()
        .then(|| conn.unchecked_transaction())
        .transpose()?;
    let before = conn.query_row(
        "SELECT rating, favorite, display_title, title_source, last_page, last_read_at, read_count, user_comment FROM galleries WHERE id=?1",
        [newer],
        |r| {
            Ok(Before {
                rating: r.get(0)?,
                favorite: r.get(1)?,
                title: r.get(2)?,
                title_source: r.get(3)?,
                last_page: r.get(4)?,
                last_read_at: r.get(5)?,
                read_count: r.get(6)?,
                carried_over: false,
                comment: r.get(7)?,
            })
        },
    )?;
    let mut done = Carried {
        before,
        ..Default::default()
    };
    done.before.carried_over = crate::internal::has(conn, newer, crate::internal::CARRIED_OVER)?;
    let (rating, favorite, title, title_source, last_page, last_read, read_count): (f64, i64, String, i64, i64, Option<i64>, i64) = conn.query_row(
        "SELECT rating, favorite, display_title, title_source, last_page, last_read_at, read_count FROM galleries WHERE id=?1",
        [older],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
    )?;
    conn.execute("UPDATE galleries SET rating=CASE WHEN rating=0 THEN ?2 ELSE rating END, favorite=MAX(favorite, ?3) WHERE id=?1", params![newer, rating, favorite])?;
    // Your comment, unless the newer one has its own.
    conn.execute("UPDATE galleries SET user_comment=(SELECT user_comment FROM galleries WHERE id=?2) WHERE id=?1 AND user_comment=''", params![newer, older])?;
    if title_source != 0 {
        conn.execute(
            "UPDATE galleries SET display_title=?2, title_source=?3 WHERE id=?1 AND title_source=0",
            params![newer, title, title_source],
        )?;
    }
    // PandEH's own markers (internal:) describe that copy (how it was downloaded, matched or
    // reviewed), not what you gave it: they stay with it. Except how to get its updates, which
    // you chose for the gallery, whichever version of it is here.
    let ways = [
        crate::internal::UPDATE_BY_ARCHIVE,
        crate::internal::UPDATE_BY_IMAGES,
    ];
    let has_way =
        crate::internal::has(conn, newer, ways[0])? || crate::internal::has(conn, newer, ways[1])?;
    for t in tags::for_gallery(conn, older)?.into_iter().filter(|t| {
        t.namespace != crate::internal::NAMESPACE || !has_way && ways.contains(&t.name.as_str())
    }) {
        let before: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM gallery_tags WHERE gallery_id=?1 AND tag_id=?2",
                params![newer, t.id],
                |r| r.get(0),
            )
            .optional()?;
        if before.is_none() {
            tags::add(conn, newer, &t.namespace, &t.name, t.source)?;
            done.tags += 1;
            done.tags_added.push((t.namespace.clone(), t.name.clone()));
        }
    }
    done.collections_added = {
        let mut st = conn.prepare("SELECT collection_id FROM collection_items WHERE gallery_id=?1 AND collection_id NOT IN (SELECT collection_id FROM collection_items WHERE gallery_id=?2)")?;
        let rows = st.query_map(params![older, newer], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<Vec<i64>>>()?
    };
    done.collections = conn.execute(
        "INSERT OR IGNORE INTO collection_items(collection_id, gallery_id, position) SELECT collection_id, ?2, position FROM collection_items WHERE gallery_id=?1",
        params![older, newer],
    )?;
    let links: Vec<(String, String)> = if back {
        Vec::new()
    } else {
        crate::db::sources(conn, older)?
    };
    for (url, site) in links {
        let had: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM gallery_sources WHERE gallery_id=?1 AND url=?2",
                params![newer, url],
                |r| r.get(0),
            )
            .optional()?;
        if had.is_none() {
            crate::db::add_source(conn, newer, &url, &site)?;
            done.links += 1;
            done.links_added.push(url.clone());
        }
    }
    if let Some(at) = last_read {
        let name: Option<String> = conn
            .query_row(
                "SELECT filename FROM pages WHERE gallery_id=?1 AND idx=?2",
                params![older, last_page],
                |r| r.get(0),
            )
            .optional()?;
        let page: Option<i64> = match name {
            Some(n) => conn
                .query_row(
                    "SELECT idx FROM pages WHERE gallery_id=?1 AND filename=?2",
                    params![newer, n],
                    |r| r.get(0),
                )
                .optional()?,
            None => None,
        };
        let page = match page {
            Some(p) => p,
            None if back && last_page > 0 => conn.query_row(
                "SELECT COALESCE(MAX(idx), 0) FROM pages WHERE gallery_id=?1 AND idx<=?2",
                params![newer, last_page],
                |r| r.get(0),
            )?,
            None => 0,
        };
        // The newer copy has pages the older did not, so it is not finished just because the older was.
        conn.execute(
            "UPDATE galleries SET last_page=?2, last_read_at=?3, read_count=MAX(read_count, ?4) WHERE id=?1 AND (last_read_at IS NULL OR last_read_at < ?3)",
            params![newer, page, at, read_count],
        )?;
        done.page = Some(page);
    }
    done.in_group = crate::groups::take_place(conn, older, newer)?;
    crate::internal::set(conn, newer, crate::internal::CARRIED_OVER, true)?;
    if let Some(tx) = own {
        tx.commit()?;
    }
    Ok(done)
}

/// What `use_instead` did.
#[derive(Debug, Default)]
pub struct Used {
    pub carried: Carried,
    /// The other copy went to the delete queue (it was not there yet).
    pub queued: bool,
    /// It was already gone from disk, and is forgotten.
    pub forgotten: bool,
}

/// Use `keep` instead of `other`: what is the user's on it moves over (`carry_over`), and it
/// goes to the delete queue for `reason`, or is forgotten when already gone from disk. Kept
/// for undo as "<what>: <their names>".
pub fn use_instead(
    conn: &Connection,
    other: i64,
    keep: i64,
    reason: &str,
    what: &str,
) -> Result<Used> {
    replace(conn, other, keep, reason, what, false)
}

/// Keep `keep`, an older copy, instead of `other`, a newer version of it (or another older
/// one): as `use_instead`, but the site links stay behind (`carry`).
pub fn keep_older(conn: &Connection, other: i64, keep: i64) -> Result<Used> {
    let reason = crate::trash::reason::OLDER_KEPT;
    replace(conn, other, keep, reason, "Kept an older version", true)
}

fn replace(
    conn: &Connection,
    other: i64,
    keep: i64,
    reason: &str,
    what: &str,
    back: bool,
) -> Result<Used> {
    let (missing, waiting): (bool, bool) = conn.query_row(
        "SELECT missing<>0, EXISTS(SELECT 1 FROM delete_queue WHERE gallery_id=?1) FROM galleries WHERE id=?1",
        [other],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let queued = !missing && !waiting;
    let summary = format!("{what}: {}", crate::history::names(conn, &[other, keep]));
    let carried = carry(conn, other, keep, back)?;
    crate::history::record_carry(conn, other, keep, &carried, queued, &summary)?;
    let forgotten = missing && forget_missing(conn, other)?;
    if queued {
        crate::trash::queue_because(conn, other, reason)?;
    }
    Ok(Used {
        carried,
        queued,
        forgotten,
    })
}

/// What the user gave a gallery that carry_over would move: shown beside each copy so
/// it's clear what "Use the newer one" takes with it.
#[derive(Debug, Default, PartialEq)]
pub struct UserData {
    pub rating: f64,
    pub favorite: bool,
    /// Tags added by hand (site and folder tags come back with a lookup anyway).
    pub own_tags: usize,
    pub collections: usize,
    pub links: usize,
    /// The page last read (0-based), when it was ever opened.
    pub read_page: Option<i64>,
    pub title_edited: bool,
    /// You left a comment on it.
    pub comment: bool,
}

pub fn user_data(conn: &Connection, gallery_id: i64) -> Result<UserData> {
    let (rating, favorite, title_source, last_page, last_read, comment): (f64, i64, i64, i64, Option<i64>, bool) = conn.query_row(
        "SELECT rating, favorite, title_source, last_page, last_read_at, user_comment<>'' FROM galleries WHERE id=?1",
        [gallery_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
    )?;
    let count = |sql: &str| -> Result<usize> {
        Ok(conn.query_row(sql, [gallery_id], |r| r.get::<_, i64>(0))? as usize)
    };
    Ok(UserData {
        rating,
        favorite: favorite != 0,
        own_tags: tags::for_gallery(conn, gallery_id)?
            .iter()
            .filter(|t| t.source == tags::SOURCE_USER && t.namespace != "internal")
            .count(),
        collections: count("SELECT COUNT(*) FROM collection_items WHERE gallery_id=?1")?,
        links: count("SELECT COUNT(*) FROM gallery_sources WHERE gallery_id=?1")?,
        read_page: last_read.map(|_| last_page),
        title_edited: title_source != 0,
        comment,
    })
}

impl UserData {
    /// "rated 4 · favorite · 3 tags you added · in 2 collections · 1 site link · read to page 12",
    /// or "" when there is nothing.
    pub fn describe(&self) -> String {
        let n =
            |k: usize, one: &str, many: &str| format!("{k} {}", if k == 1 { one } else { many });
        let mut parts = Vec::new();
        if self.rating > 0.0 {
            parts.push(format!("rated {}", tags::rating_text(self.rating)));
        }
        if self.favorite {
            parts.push("favorite".to_string());
        }
        if self.own_tags > 0 {
            parts.push(n(self.own_tags, "tag you added", "tags you added"));
        }
        if self.collections > 0 {
            parts.push(format!(
                "in {}",
                n(self.collections, "collection", "collections")
            ));
        }
        if self.links > 0 {
            parts.push(n(self.links, "site link", "site links"));
        }
        if let Some(p) = self.read_page {
            parts.push(format!("read to page {}", p + 1));
        }
        if self.title_edited {
            parts.push("title edited".to_string());
        }
        if self.comment {
            parts.push("your comment".to_string());
        }
        parts.join(" · ")
    }
}

/// Forget an older copy that is no longer on disk, once its data was carried over.
pub fn forget_missing(conn: &Connection, gallery_id: i64) -> Result<bool> {
    Ok(conn.execute(
        "DELETE FROM galleries WHERE id=?1 AND missing=1",
        [gallery_id],
    )? > 0)
}

/// Pairs found by the pages' contents, for renamed files (a compilation renumbering a
/// chapter's pages): pages of the same size in two galleries are read and compared whole,
/// and a pair is kept when the smaller gallery's pages are (nearly) all in the bigger one.
/// Only galleries that share enough page sizes are read; hashes are kept in page_hashes
/// while a page's size and date are unchanged. Pairs in `known` (found by name already),
/// ignored ones and galleries under a root missing from `roots` (offline) are left out.
/// `each` hears (pairs checked, of how many) and stops the work by returning false.
pub fn find_by_content(
    conn: &Connection,
    roots: &HashMap<i64, std::path::PathBuf>,
    only: Option<&[i64]>,
    known: &[Version],
    each: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<Vec<Version>> {
    // (gallery) → its pages: (idx, size, mtime, filename).
    type Page = (i64, i64, i64, String);
    let mut pages: HashMap<i64, Vec<Page>> = HashMap::new();
    {
        let mut st = conn.prepare(
            "SELECT p.gallery_id, p.idx, p.size_bytes, p.mtime, p.filename FROM pages p JOIN galleries g ON g.id=p.gallery_id WHERE g.missing=0",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            pages
                .entry(r.get(0)?)
                .or_default()
                .push((r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?));
        }
    }
    let places: HashMap<i64, (i64, String, i64)> = {
        let mut st =
            conn.prepare("SELECT id, root_id, path, kind FROM galleries WHERE missing=0")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let ignored = crate::dupes::not_paired(conn)?;
    let known: HashSet<(i64, i64)> = known.iter().map(|v| (v.older, v.newer)).collect();
    let only: Option<HashSet<i64>> = only.map(|ids| ids.iter().copied().collect());

    // Which galleries hold a page of each size.
    let mut by_size: HashMap<i64, HashSet<i64>> = HashMap::new();
    for (&gid, ps) in &pages {
        for p in ps {
            by_size.entry(p.1).or_default().insert(gid);
        }
    }
    // Candidate pairs: the smaller gallery's sizes (nearly) all found in the bigger one.
    let mut candidates: Vec<(i64, i64)> = Vec::new();
    for (&older, ps) in &pages {
        if ps.len() < MIN_PAGES {
            continue;
        }
        let mut overlap: HashMap<i64, usize> = HashMap::new();
        for p in ps {
            let Some(hs) = by_size.get(&p.1) else {
                continue;
            };
            if hs.len() > COMMON {
                continue;
            }
            for &h in hs {
                if h != older {
                    *overlap.entry(h).or_default() += 1;
                }
            }
        }
        for (newer, shared) in overlap {
            let bigger = pages.get(&newer).map_or(0, Vec::len) > ps.len();
            if !bigger
                || (shared as f64) < SHARED * ps.len() as f64
                || known.contains(&(older, newer))
                || ignored.contains(&(older.min(newer), older.max(newer)))
            {
                continue;
            }
            if only
                .as_ref()
                .is_some_and(|o| !o.contains(&older) && !o.contains(&newer))
            {
                continue;
            }
            candidates.push((older, newer));
        }
    }
    candidates.sort_unstable();

    let mut out = Vec::new();
    let total = candidates.len();
    for (n, (older, newer)) in candidates.into_iter().enumerate() {
        if !each(n, total) {
            break;
        }
        let sizes_new: HashSet<i64> = pages[&newer].iter().map(|p| p.1).collect();
        let sizes_old: HashSet<i64> = pages[&older].iter().map(|p| p.1).collect();
        // Hash the pages whose size the other gallery has too.
        let hashes = |gid: i64, wanted: &HashSet<i64>| -> Result<Option<HashSet<[u8; 32]>>> {
            let Some((root_id, rel, kind)) = places.get(&gid) else {
                return Ok(None);
            };
            let Some(root) = roots.get(root_id) else {
                return Ok(None);
            };
            let mut set = HashSet::new();
            for p in pages[&gid].iter().filter(|p| wanted.contains(&p.1)) {
                if let Some(h) = page_hash(conn, root, rel, *kind, gid, p)? {
                    set.insert(h);
                }
            }
            Ok(Some(set))
        };
        let Some(new_h) = hashes(newer, &sizes_old)? else {
            continue;
        };
        // The older pages found in the newer gallery, by their hashes (one per page).
        let shared = {
            let Some((root_id, rel, kind)) = places.get(&older) else {
                continue;
            };
            let Some(root) = roots.get(root_id) else {
                continue;
            };
            let mut n = 0;
            for p in pages[&older].iter().filter(|p| sizes_new.contains(&p.1)) {
                if page_hash(conn, root, rel, *kind, older, p)?.is_some_and(|h| new_h.contains(&h))
                {
                    n += 1;
                }
            }
            n
        };
        let older_pages = pages[&older].len();
        let newer_pages = pages[&newer].len();
        if shared == 0 || (shared as f64) < SHARED * older_pages as f64 {
            continue;
        }
        out.push(Version {
            older,
            newer,
            shared,
            older_pages,
            newer_pages,
            older_missing: false,
            contained: newer_pages >= CONTAINED * older_pages,
            by_content: true,
        });
    }
    out.sort_by_key(|v| (v.newer, v.older));
    Ok(out)
}

/// A page's whole-file hash, from page_hashes while its size and date are unchanged, or
/// read now (and kept). None when the file cannot be read.
fn page_hash(
    conn: &Connection,
    root: &std::path::Path,
    rel: &str,
    kind: i64,
    gid: i64,
    p: &(i64, i64, i64, String),
) -> Result<Option<[u8; 32]>> {
    let (idx, size, mtime, name) = p;
    let kept: Option<Vec<u8>> = conn
        .prepare_cached("SELECT hash FROM page_hashes WHERE gallery_id=?1 AND idx=?2 AND size_bytes=?3 AND mtime=?4")?
        .query_row(params![gid, idx, size, mtime], |r| r.get(0))
        .optional()?;
    if let Some(h) = kept.and_then(|h| <[u8; 32]>::try_from(h.as_slice()).ok()) {
        return Ok(Some(h));
    }
    let Ok(bytes) = crate::io::read_page(&crate::io::PageSource::new(root, rel, kind, name)) else {
        return Ok(None);
    };
    let h = *blake3::hash(&bytes).as_bytes();
    conn.prepare_cached("INSERT OR REPLACE INTO page_hashes(gallery_id, idx, size_bytes, mtime, hash) VALUES (?1, ?2, ?3, ?4, ?5)")?
        .execute(params![gid, idx, size, mtime, &h[..]])?;
    Ok(Some(h))
}

/// The kept whole-file hashes of a gallery's pages (from find_by_content), by page index:
/// lines a content-matched pair up page by page.
pub fn kept_hashes(conn: &Connection, gid: i64) -> Result<HashMap<i64, [u8; 32]>> {
    let mut st = conn.prepare("SELECT h.idx, h.hash FROM page_hashes h JOIN pages p ON p.gallery_id=h.gallery_id AND p.idx=h.idx AND p.size_bytes=h.size_bytes AND p.mtime=h.mtime WHERE h.gallery_id=?1")?;
    let rows = st.query_map([gid], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
    })?;
    Ok(rows
        .flatten()
        .filter_map(|(i, h)| Some((i, <[u8; 32]>::try_from(h.as_slice()).ok()?)))
        .collect())
}
