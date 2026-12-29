//! Version chains on the site. A gallery updated on E-Hentai becomes a new
//! gallery (a new number) whose parent is the old one; every version shares the
//! number of the first. The site's metadata says, for each gallery, the first
//! version and the newest (current) one. With that recorded for linked galleries:
//! - the library's copies of one work are known to belong together, even when
//!   each is linked to a different version;
//! - the newest copy in the library is the one marked when the site has a newer
//!   version still ("newer version", with the link to it);
//! - older copies are marked as having a newer copy in the library ("newer copy").

use crate::internal;
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;

/// Record what the site says about a linked gallery's versions, and mark its chain again.
pub fn record(
    conn: &Connection,
    gallery_id: i64,
    gid: i64,
    first: i64,
    current: i64,
    current_url: &str,
    now_ms: i64,
) -> Result<()> {
    let old_first: Option<i64> = conn
        .query_row(
            "SELECT first_gid FROM gallery_chain WHERE gallery_id=?1",
            [gallery_id],
            |r| r.get(0),
        )
        .optional()?;
    conn.execute(
        "INSERT INTO gallery_chain(gallery_id, gid, first_gid, current_gid, current_url, checked_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(gallery_id) DO UPDATE SET gid=?2, first_gid=?3, current_gid=?4, current_url=?5, checked_at=?6",
        params![gallery_id, gid, first, current, current_url, now_ms],
    )?;
    if let Some(f) = old_first.filter(|f| *f != first) {
        recompute(conn, f)?;
    }
    recompute(conn, first)
}

/// The gallery is no longer linked: out of its chain.
pub fn forget(conn: &Connection, gallery_id: i64) -> Result<()> {
    let first: Option<i64> = conn
        .query_row(
            "SELECT first_gid FROM gallery_chain WHERE gallery_id=?1",
            [gallery_id],
            |r| r.get(0),
        )
        .optional()?;
    conn.execute(
        "DELETE FROM gallery_chain WHERE gallery_id=?1",
        [gallery_id],
    )?;
    internal::set(conn, gallery_id, internal::NEWER_COPY, false)?;
    if let Some(f) = first {
        recompute(conn, f)?;
    }
    Ok(())
}

/// A linked gallery in its chain.
struct Copy {
    gallery_id: i64,
    gid: i64,
    current_gid: i64,
    missing: bool,
}

/// What one chain's galleries should be marked: the newest copy in the library gets "newer
/// version" when the site has a newer one still; every older copy gets "newer copy".
/// (gallery, newer copy, newer version)
fn marks(chain: &[Copy]) -> impl Iterator<Item = (i64, bool, bool)> + '_ {
    let newest_here = chain
        .iter()
        .filter(|c| !c.missing)
        .map(|c| c.gid)
        .max()
        .unwrap_or(0);
    let newest_on_site = chain
        .iter()
        .map(|c| c.current_gid.max(c.gid))
        .max()
        .unwrap_or(0);
    chain.iter().map(move |c| {
        let older_copy = !c.missing && c.gid < newest_here;
        let newer_on_site = !c.missing && !older_copy && newest_on_site > c.gid;
        (c.gallery_id, older_copy, newer_on_site)
    })
}

/// Mark one chain's galleries again (see `marks`).
pub fn recompute(conn: &Connection, first: i64) -> Result<()> {
    let chain: Vec<Copy> = {
        let mut st = conn.prepare_cached(
            "SELECT c.gallery_id, c.gid, c.current_gid, g.missing<>0 FROM gallery_chain c JOIN galleries g ON g.id=c.gallery_id WHERE c.first_gid=?1",
        )?;
        let rows = st.query_map([first], |r| {
            Ok(Copy {
                gallery_id: r.get(0)?,
                gid: r.get(1)?,
                current_gid: r.get(2)?,
                missing: r.get(3)?,
            })
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (id, copy, version) in marks(&chain) {
        internal::set(conn, id, internal::NEWER_COPY, copy)?;
        internal::set(conn, id, internal::NEWER_VERSION, version)?;
    }
    Ok(())
}

/// Turn updates off for a gallery, or on again: its newer-version marker goes, or comes back
/// when the site has one.
pub fn set_updates(conn: &Connection, gallery_id: i64, on: bool) -> Result<()> {
    internal::set(conn, gallery_id, internal::UPDATES_OFF, !on)?;
    if !on {
        return internal::set(conn, gallery_id, internal::NEWER_VERSION, false);
    }
    let first: Option<i64> = conn
        .query_row(
            "SELECT first_gid FROM gallery_chain WHERE gallery_id=?1",
            [gallery_id],
            |r| r.get(0),
        )
        .optional()?;
    match first {
        Some(first) => recompute(conn, first),
        // Its versions weren't read: by the page counts, as when it was matched.
        None => {
            let more: bool = conn.query_row(
                "SELECT page_count>0 AND site_pages>page_count FROM galleries WHERE id=?1",
                [gallery_id],
                |r| r.get(0),
            )?;
            if more || newest_on_site(conn, gallery_id)?.is_some() {
                internal::set(conn, gallery_id, internal::NEWER_VERSION, true)?;
            }
            Ok(())
        }
    }
}

/// Mark every chain again (after a scan: copies may have been deleted or come back). How many
/// marks changed. This runs after every scan and nearly always finds them right, so it reads
/// them all at once and writes only those that aren't: a write for each linked gallery kept
/// the window from answering for a second in a library of 20,000.
pub fn recompute_all(conn: &Connection) -> Result<usize> {
    let mut chains: HashMap<i64, Vec<Copy>> = HashMap::new();
    {
        let mut st = conn.prepare(
            "SELECT c.gallery_id, c.gid, c.current_gid, g.missing<>0, c.first_gid FROM gallery_chain c JOIN galleries g ON g.id=c.gallery_id",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            chains.entry(r.get(4)?).or_default().push(Copy {
                gallery_id: r.get(0)?,
                gid: r.get(1)?,
                current_gid: r.get(2)?,
                missing: r.get(3)?,
            });
        }
    }
    let copies = internal::marked(conn, internal::NEWER_COPY)?;
    let versions = internal::marked(conn, internal::NEWER_VERSION)?;
    // Never marked with a newer version (see `internal::set`).
    let off = internal::updates_off(conn)?;
    let mut wrong: Vec<(i64, &str, bool)> = Vec::new();
    for (id, copy, version) in chains.values().flat_map(|c| marks(c)) {
        if copies.contains(&id) != copy {
            wrong.push((id, internal::NEWER_COPY, copy));
        }
        let version = version && !off.contains(&id);
        if versions.contains(&id) != version {
            wrong.push((id, internal::NEWER_VERSION, version));
        }
    }
    if !wrong.is_empty() {
        let tx = conn.unchecked_transaction()?;
        for (id, name, on) in &wrong {
            internal::set(&tx, *id, name, *on)?;
        }
        tx.commit()?;
    }
    Ok(wrong.len())
}

/// One gallery's place in its chain, for the Details panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    /// The newest version on the site, when it is newer than every copy here.
    pub newest_on_site: Option<String>,
    /// The other copies here, newest first: (gallery id, title, newer than this one).
    pub copies: Vec<(i64, String, bool)>,
}

pub fn place(conn: &Connection, gallery_id: i64) -> Result<Option<Place>> {
    let Some((gid, first)): Option<(i64, i64)> = conn
        .query_row(
            "SELECT gid, first_gid FROM gallery_chain WHERE gallery_id=?1",
            [gallery_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
    else {
        return Ok(None);
    };
    let mut place = Place::default();
    let mut st = conn.prepare_cached(
        "SELECT c.gallery_id, c.gid, c.current_gid, c.current_url, g.display_title, g.missing FROM gallery_chain c JOIN galleries g ON g.id=c.gallery_id
          WHERE c.first_gid=?1 ORDER BY c.gid DESC",
    )?;
    let rows = st.query_map([first], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, i64>(5)? != 0,
        ))
    })?;
    let mut newest_here = gid;
    let mut newest: Option<(i64, String)> = None;
    for row in rows {
        let (id, other_gid, current, url, title, missing) = row?;
        if current > newest.as_ref().map_or(0, |n| n.0) && !url.is_empty() {
            newest = Some((current, url));
        }
        if missing {
            continue;
        }
        newest_here = newest_here.max(other_gid);
        if id != gallery_id {
            place.copies.push((id, title, other_gid > gid));
        }
    }
    place.newest_on_site = newest.filter(|n| n.0 > newest_here).map(|n| n.1);
    Ok(Some(place))
}

/// Settings "newest_version:<gallery id>": "<the link of the gallery here> <the link of its
/// newest version>", for a site whose numbers stay out of `gallery_chain` (Koakuma). The same
/// link twice: asked, and the site named none.
const NEWEST: &str = "newest_version:";

/// What a site other than E-Hentai says is the newest version of a gallery here, linked to it
/// as `own`. None: that is the newest.
pub fn set_newest(
    conn: &Connection,
    gallery_id: i64,
    own: &str,
    newest: Option<&str>,
) -> Result<()> {
    let key = format!("{NEWEST}{gallery_id}");
    match newest.filter(|n| *n != own) {
        Some(n) => crate::db::set_setting(conn, &key, &format!("{own} {n}")),
        None => {
            conn.execute("DELETE FROM settings WHERE key=?1", [key])?;
            Ok(())
        }
    }
}

/// The site was asked about a gallery marked as having a newer version (by its page count),
/// and didn't say which it is: noted, so that `due` doesn't ask again at once.
pub fn newest_unsaid(conn: &Connection, gallery_id: i64, own: &str) -> Result<()> {
    let key = format!("{NEWEST}{gallery_id}");
    if crate::db::get_setting(conn, &key).is_none()
        && internal::has(conn, gallery_id, internal::NEWER_VERSION)?
    {
        crate::db::set_setting(conn, &key, &format!("{own} {own}"))?;
    }
    Ok(())
}

/// The newest version of a gallery here on its site, by link, when that is not here: by its
/// version chain, or for one that isn't in any, by what its other site said (`set_newest`).
pub fn newest_on_site(conn: &Connection, gallery_id: i64) -> Result<Option<String>> {
    if let Some(p) = place(conn, gallery_id)? {
        return Ok(p.newest_on_site);
    }
    let Some(said) = crate::db::get_setting(conn, &format!("{NEWEST}{gallery_id}")) else {
        return Ok(None);
    };
    let Some((own, newest)) = said.split_once(' ').filter(|(own, newest)| own != newest) else {
        return Ok(None);
    };
    // Linked to another gallery since: it was said of that one.
    let linked = crate::db::sources(conn, gallery_id)?;
    if !linked.iter().any(|(u, _)| u == own) {
        return Ok(None);
    }
    let here: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM gallery_sources s JOIN galleries g ON g.id=s.gallery_id WHERE s.url=?1 AND g.missing=0)",
        [newest],
        |r| r.get(0),
    )?;
    Ok((!here).then(|| newest.to_string()))
}

/// A link to a site that says a gallery's versions.
fn says_versions(url: &str) -> bool {
    gallery_ids(url).is_some() || url.contains("://koakuma.")
}

/// The version on the site that would replace all of these copies: `newest`, and `older` ones
/// it replaces itself (Dupe Checker → Newer versions). None when the site has none newer than
/// `newest`, or that isn't known: an older copy may be linked to another gallery altogether,
/// so what it says counts only when `newest` is linked to none.
pub fn newer_than_all(conn: &Connection, newest: i64, older: &[i64]) -> Result<Option<String>> {
    let linked = crate::db::sources(conn, newest)?;
    if place(conn, newest)?.is_some() || linked.iter().any(|(u, _)| says_versions(u)) {
        return newest_on_site(conn, newest);
    }
    for id in older {
        if let Some(url) = newest_on_site(conn, *id)? {
            return Ok(Some(url));
        }
    }
    Ok(None)
}

/// What the site says of two copies here: versions of one gallery (the same first
/// version), and which of the two it has as the newer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pair {
    /// One gallery's versions, `b` the newer upload.
    BNewer,
    /// One gallery's versions, `a` the newer upload.
    ANewer,
    /// Linked to the same version on the site.
    Same,
}

/// Whether the site has the galleries linked to `a` and `b` as versions of one gallery;
/// None when either is not linked (or its versions not read yet), or they are not.
pub fn pair(conn: &Connection, a: i64, b: i64) -> Result<Option<Pair>> {
    let get = |id: i64| -> Result<Option<(i64, i64)>> {
        Ok(conn
            .prepare_cached("SELECT gid, first_gid FROM gallery_chain WHERE gallery_id=?1")?
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?)
    };
    let (Some((ga, fa)), Some((gb, fb))) = (get(a)?, get(b)?) else {
        return Ok(None);
    };
    if fa != fb {
        return Ok(None);
    }
    Ok(Some(match ga.cmp(&gb) {
        std::cmp::Ordering::Less => Pair::BNewer,
        std::cmp::Ordering::Greater => Pair::ANewer,
        std::cmp::Ordering::Equal => Pair::Same,
    }))
}

/// What the site says of two copies here whose pages say that one is an older version of the
/// other (versions::find).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Says {
    /// Linked to an older and a newer version of one gallery.
    Versions,
    /// Both linked to the same gallery: the smaller is an older download of it.
    SameGallery,
    /// The newer one's gallery replaced earlier versions on the site, and the older copy is
    /// linked to nothing (a replaced gallery no longer comes up in the site's search).
    HasEarlier,
    /// Versions of one gallery, but the copy with fewer pages is linked to the newer one.
    OtherWay,
}

impl Says {
    /// The site bears out that one is an older version of the other.
    pub fn agrees(self) -> bool {
        self != Says::OtherWay
    }
}

pub fn says(conn: &Connection, older: i64, newer: i64) -> Result<Option<Says>> {
    match pair(conn, older, newer)? {
        Some(Pair::BNewer) => return Ok(Some(Says::Versions)),
        Some(Pair::Same) => return Ok(Some(Says::SameGallery)),
        Some(Pair::ANewer) => return Ok(Some(Says::OtherWay)),
        None => {}
    }
    // Read from the site's pages (Koakuma's).
    let linked: bool = conn
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM version_links WHERE older=?1 AND newer=?2)")?
        .query_row([older, newer], |r| r.get(0))?;
    if linked {
        return Ok(Some(Says::Versions));
    }
    let earlier: bool = conn
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM gallery_chain WHERE gallery_id=?2 AND first_gid>0 AND first_gid<gid)
                AND EXISTS(SELECT 1 FROM galleries WHERE id=?1 AND source_url IS NULL)
                AND NOT EXISTS(SELECT 1 FROM gallery_chain WHERE gallery_id=?1)",
        )?
        .query_row([older, newer], |r| r.get(0))?;
    Ok(earlier.then_some(Says::HasEarlier))
}

/// Copies here that the site's version history says a newer copy here replaces: (older
/// copy, the newest copy of its gallery here), for every copy linked to an older version
/// of a gallery than another copy on disk is. Left out: copies already in the delete
/// queue, and pairs said not to be versions (or duplicates).
/// Two copies here a site's pages say are an older and a newer version of one gallery
/// (for sites whose version history is read from their pages, see `version_links`).
pub fn record_link(
    conn: &Connection,
    older: i64,
    newer: i64,
    site: &str,
    now_ms: i64,
) -> Result<()> {
    if older != newer {
        conn.execute(
            "INSERT INTO version_links(older, newer, site, seen_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(older, newer) DO UPDATE SET seen_at=?4",
            params![older, newer, site, now_ms],
        )?;
    }
    Ok(())
}

pub fn superseded(conn: &Connection) -> Result<Vec<(i64, i64)>> {
    let mut st = conn.prepare(
        "SELECT c.gallery_id, c.first_gid, c.gid FROM gallery_chain c JOIN galleries g ON g.id=c.gallery_id
          WHERE g.missing=0 ORDER BY c.first_gid, c.gid DESC, c.gallery_id",
    )?;
    let rows: Vec<(i64, i64, i64)> = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    // The newest copy of the chain being read: (first, its gid, its gallery).
    let mut newest: Option<(i64, i64, i64)> = None;
    for (id, first, gid) in rows {
        match newest {
            Some((f, top, keep)) if f == first => {
                if gid < top {
                    let queued: bool = conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM delete_queue WHERE gallery_id=?1)",
                        [id],
                        |r| r.get(0),
                    )?;
                    let ignored: bool = conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM dupe_ignored WHERE a=?1 AND b=?2)",
                        [id.min(keep), id.max(keep)],
                        |r| r.get(0),
                    )?;
                    if !queued && !ignored {
                        out.push((id, keep));
                    }
                }
            }
            _ => newest = Some((first, gid, id)),
        }
    }
    // Versions known from the sites' pages: each older copy to the newest copy here its
    // links lead to (older → newer → newer still), skipping copies gone from disk.
    let links: Vec<(i64, i64)> = {
        let mut st = conn.prepare(
            "SELECT v.older, v.newer FROM version_links v JOIN galleries a ON a.id=v.older JOIN galleries b ON b.id=v.newer
              WHERE a.missing=0 ORDER BY v.seen_at DESC",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let on_disk = |id: i64| -> Result<bool> {
        Ok(conn
            .query_row("SELECT missing=0 FROM galleries WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .unwrap_or(false))
    };
    let mut olders: Vec<i64> = links.iter().map(|l| l.0).collect();
    olders.dedup();
    for older in olders {
        if out.iter().any(|(o, _)| *o == older) {
            continue;
        }
        // Follow the newer links as far as they go; the last copy on disk is the one kept.
        let (mut at, mut keep, mut steps) = (older, None, 0);
        while let Some(&(_, next)) = links.iter().find(|(o, n)| *o == at && *n != older) {
            if on_disk(next)? {
                keep = Some(next);
            }
            at = next;
            steps += 1;
            if steps > 20 {
                break;
            }
        }
        let Some(keep) = keep else { continue };
        let queued: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM delete_queue WHERE gallery_id=?1)",
            [older],
            |r| r.get(0),
        )?;
        let ignored: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM dupe_ignored WHERE a=?1 AND b=?2)",
            [older.min(keep), older.max(keep)],
            |r| r.get(0),
        )?;
        if !queued && !ignored {
            out.push((older, keep));
        }
    }
    // A copy the user hid is settled: hidden to be kept, not to be deleted.
    let hidden = crate::internal::hidden(conn)?;
    out.retain(|(older, keep)| !hidden.contains(older) && !hidden.contains(keep));
    // Nor is one replaced by itself that updates are off for.
    let off = crate::internal::updates_off(conn)?;
    out.retain(|(older, _)| !off.contains(older));
    Ok(out)
}

/// A gallery here whose newest version on the site isn't here.
#[derive(Clone, Debug, PartialEq)]
pub struct Waiting {
    /// The newest copy here that isn't hidden or about to be deleted.
    pub gallery_id: i64,
    /// The newest version's number and link.
    pub newest: i64,
    pub url: String,
    /// Size of the copy here, in bytes.
    pub size: i64,
}

/// Every gallery with a newer version on the site than any copy here, the newest uploads
/// first. Not those whose every copy is hidden or in the delete queue: they aren't wanted.
/// Nor those whose newest copy here has updates turned off.
pub fn waiting(conn: &Connection) -> Result<Vec<Waiting>> {
    let hidden = crate::internal::hidden(conn)?;
    let mut st = conn.prepare(
        "SELECT c.first_gid, c.gallery_id, c.gid, c.current_gid, c.current_url, g.size_bytes,
                EXISTS(SELECT 1 FROM delete_queue q WHERE q.gallery_id=c.gallery_id)
           FROM gallery_chain c JOIN galleries g ON g.id=c.gallery_id
          WHERE g.missing=0 ORDER BY c.first_gid, c.gid DESC, c.gallery_id",
    )?;
    let mut rows = st.query([])?;
    let mut out: Vec<Waiting> = Vec::new();
    // The family being read: its first version, the newest copy here, what it comes to.
    let mut family: Option<(i64, i64, Waiting)> = None;
    let mut done = |f: Option<(i64, i64, Waiting)>| {
        if let Some((_, newest_here, w)) = f {
            if w.gallery_id != 0 && w.newest > newest_here && !w.url.is_empty() {
                out.push(w);
            }
        }
    };
    while let Some(r) = rows.next()? {
        let (first, id, gid): (i64, i64, i64) = (r.get(0)?, r.get(1)?, r.get(2)?);
        let (current, url, size): (i64, String, i64) = (r.get(3)?, r.get(4)?, r.get(5)?);
        let unwanted = r.get::<_, bool>(6)? || hidden.contains(&id);
        if family.as_ref().is_none_or(|f| f.0 != first) {
            let none = Waiting {
                gallery_id: 0,
                newest: 0,
                url: String::new(),
                size: 0,
            };
            done(family.replace((first, gid, none)));
        }
        if let Some((_, _, w)) = &mut family {
            if current > w.newest && !url.is_empty() {
                (w.newest, w.url) = (current, url);
            }
            if w.gallery_id == 0 && !unwanted {
                (w.gallery_id, w.size) = (id, size);
            }
        }
    }
    done(family);
    let off = crate::internal::updates_off(conn)?;
    out.retain(|w| !off.contains(&w.gallery_id));
    out.sort_by_key(|w| std::cmp::Reverse(w.newest));
    Ok(out)
}

/// Linked galleries whose versions have not been checked since `before` (never
/// checked first): (gallery id, source link). Galleries busy in the lookup are left out,
/// and so are ones whose last try failed since (removed from the site, say), or, where the
/// answer isn't kept here (Koakuma's), came back since. One of Koakuma's marked as having a
/// newer version, from before its link was kept, is asked about once more for it.
pub fn due(conn: &Connection, before: i64, limit: usize) -> Result<Vec<(i64, String)>> {
    let mut st = conn.prepare(&format!(
        "SELECT g.id, g.source_url FROM galleries g LEFT JOIN gallery_chain c ON c.gallery_id=g.id
          WHERE g.missing=0 AND g.source_url IS NOT NULL AND (c.checked_at IS NULL OR c.checked_at < ?1)
            AND NOT EXISTS (SELECT 1 FROM lookup_queue q WHERE q.gallery_id=g.id
                              AND (q.state IN ('pending', 'identified', 'review') OR (q.state='failed' AND q.updated_at >= ?1)
                                   OR (c.checked_at IS NULL AND q.state='done' AND q.updated_at >= ?1
                                       AND NOT (g.source_url LIKE '%://koakuma.%'
                                                AND EXISTS (SELECT 1 FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id
                                                             WHERE gt.gallery_id=g.id AND t.namespace='internal' AND t.name='newer version')
                                                AND NOT EXISTS (SELECT 1 FROM settings WHERE key='newest_version:' || g.id)))))
          ORDER BY c.checked_at IS NOT NULL, c.checked_at, g.id LIMIT {limit}"
    ))?;
    let rows = st.query_map([before], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The gallery number and token in an E-Hentai or ExHentai gallery link
/// (…/g/<gid>/<token>/), for exports.
pub fn gallery_ids(url: &str) -> Option<(i64, String)> {
    if !(url.contains("e-hentai.org/") || url.contains("exhentai.org/")) {
        return None;
    }
    let rest = &url[url.find("/g/")? + 3..];
    let mut parts = rest.split('/');
    let gid: i64 = parts.next()?.parse().ok()?;
    let token = parts.next()?.to_string();
    (!token.is_empty() && token.bytes().all(|b| b.is_ascii_hexdigit())).then_some((gid, token))
}

/// What the library knows about a gallery's version chain, for exports:
/// {"first_gid", "newest_gid", "newest_url", "checked_at"}, or null.
pub fn export_json(conn: &Connection, gallery_id: i64) -> Result<serde_json::Value> {
    Ok(conn
        .query_row("SELECT first_gid, current_gid, current_url, checked_at FROM gallery_chain WHERE gallery_id=?1", [gallery_id], |r| {
            Ok(serde_json::json!({"first_gid": r.get::<_, i64>(0)?, "newest_gid": r.get::<_, i64>(1)?, "newest_url": r.get::<_, String>(2)?, "checked_at": r.get::<_, i64>(3)?}))
        })
        .optional()?
        .unwrap_or(serde_json::Value::Null))
}
