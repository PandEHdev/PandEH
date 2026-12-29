//! Tags the program keeps itself, in the `internal` namespace (`peh:` for short):
//! decisions and findings worth searching for later. Each is set and cleared by
//! the events that change it, so they never contradict the current state.

use crate::tags;
use anyhow::Result;
use rusqlite::{params, Connection};

pub const NAMESPACE: &str = "internal";

/// The user settled a Review entry (picked a match, entered a link or skipped).
pub const REVIEWED: &str = "reviewed";
/// "None of these", and no link entered: one to come back to.
pub const SKIPPED: &str = "skipped";
/// The source link was entered by hand.
pub const LINKED_BY_HAND: &str = "linked by hand";
/// It received the user's data from an older copy (a newer version).
pub const CARRIED_OVER: &str = "carried over";
/// The matched gallery on the site has a different page count (an incomplete download?).
pub const PAGE_MISMATCH: &str = "page mismatch";
/// The matched gallery on the site has more pages than this copy: usually a newer version
/// (an ongoing gallery updated since this was downloaded); now and then an incomplete download.
pub const NEWER_VERSION: &str = "newer version";
/// A newer version of it (on the site's version chain) is in the library too: an older copy.
pub const NEWER_COPY: &str = "newer copy";
/// Matched by the lookup on its own (confident title, same page count): nobody had to look.
pub const AUTO_MATCHED: &str = "auto matched";
/// Linked from a gallery page sent by the browser companion.
pub const FROM_BROWSER: &str = "from browser";
/// A chapter (or part) whose pages are all in a bigger gallery here, a compilation: marked
/// by hand from Dupe Checker → Newer versions (Mark as chapter).
pub const IN_COMPILATION: &str = "in a compilation";
/// Downloaded by PandEH image by image (Download images), not as an archive.
pub const IMAGE_DOWNLOAD: &str = "image download";
/// Its link was listed by the lookup's Other edition check (the folder name and the site
/// name different editions) and the user said it's right as it is.
pub const EDITION_CHECKED: &str = "edition checked";

/// Hidden by the user: left out of the library and the Dupe Checker, its files untouched
/// (one of two releases of a gallery, say, kept without being in the way).
pub const HIDDEN: &str = "hidden";
/// SQL: the ids of the hidden galleries.
pub const HIDDEN_IDS: &str = "SELECT hgt.gallery_id FROM tags ht JOIN gallery_tags hgt ON hgt.tag_id=ht.id WHERE ht.namespace='internal' AND ht.name='hidden'";

/// The galleries the user hid.
pub fn hidden(conn: &Connection) -> Result<std::collections::HashSet<i64>> {
    let mut st = conn.prepare_cached(HIDDEN_IDS)?;
    let rows = st.query_map([], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The user turned updates off for it: a newer version on the site isn't pointed out or
/// downloaded by itself, and none replaces this copy unless the user says so.
pub const UPDATES_OFF: &str = "updates off";

/// How the user wants its newer versions downloaded, whatever Settings say: as an archive,
/// or image by image. At most one of the two; a newer version takes it over.
pub const UPDATE_BY_ARCHIVE: &str = "update by archive";
pub const UPDATE_BY_IMAGES: &str = "update by images";

/// Set it (one of the two above), or None: as Settings say.
pub fn set_update_way(conn: &Connection, gallery_id: i64, way: Option<&str>) -> Result<()> {
    for name in [UPDATE_BY_ARCHIVE, UPDATE_BY_IMAGES] {
        set(conn, gallery_id, name, way == Some(name))?;
    }
    Ok(())
}

/// The galleries with updates turned off.
pub fn updates_off(conn: &Connection) -> Result<std::collections::HashSet<i64>> {
    marked(conn, UPDATES_OFF)
}

/// The galleries with this internal tag.
pub fn marked(conn: &Connection, name: &str) -> Result<std::collections::HashSet<i64>> {
    let mut st = conn.prepare_cached(
        "SELECT gt.gallery_id FROM tags t JOIN gallery_tags gt ON gt.tag_id=t.id WHERE t.namespace=?1 AND t.name=?2",
    )?;
    let rows = st.query_map([NAMESPACE, name], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Every internal tag, for the tag box's suggestions and the docs.
pub const ALL: &[&str] = &[
    AUTO_MATCHED,
    FROM_BROWSER,
    REVIEWED,
    SKIPPED,
    LINKED_BY_HAND,
    CARRIED_OVER,
    PAGE_MISMATCH,
    NEWER_VERSION,
    NEWER_COPY,
    IN_COMPILATION,
    IMAGE_DOWNLOAD,
    EDITION_CHECKED,
    HIDDEN,
    UPDATES_OFF,
    UPDATE_BY_ARCHIVE,
    UPDATE_BY_IMAGES,
];

/// Turn an internal tag on or off for a gallery.
pub fn set(conn: &Connection, gallery_id: i64, name: &str, on: bool) -> Result<()> {
    // Several places find that the site has a newer version; none marks one with updates off.
    let on = on && !(name == NEWER_VERSION && has(conn, gallery_id, UPDATES_OFF)?);
    if on {
        tags::add(conn, gallery_id, NAMESPACE, name, tags::SOURCE_IMPORTED)
    } else {
        conn.prepare_cached("DELETE FROM gallery_tags WHERE gallery_id=?1 AND tag_id=(SELECT id FROM tags WHERE namespace=?2 AND name=?3)")?
            .execute(params![gallery_id, NAMESPACE, name])?;
        Ok(())
    }
}

pub fn has(conn: &Connection, gallery_id: i64, name: &str) -> Result<bool> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE gt.gallery_id=?1 AND t.namespace=?2 AND t.name=?3")?
        .exists(params![gallery_id, NAMESPACE, name])?)
}

/// Metadata from a site was applied: the gallery is matched, so not "skipped";
/// and whether the site's page count agrees with the local one.
pub fn matched(conn: &Connection, gallery_id: i64, site_pages: i64) -> Result<()> {
    set(conn, gallery_id, SKIPPED, false)?;
    let local: i64 = conn.query_row(
        "SELECT page_count FROM galleries WHERE id=?1",
        [gallery_id],
        |r| r.get(0),
    )?;
    if site_pages > 0 {
        conn.execute(
            "UPDATE galleries SET site_pages=?2 WHERE id=?1",
            params![gallery_id, site_pages],
        )?;
    }
    set(
        conn,
        gallery_id,
        PAGE_MISMATCH,
        site_pages > 0 && site_pages != local,
    )?;
    set(
        conn,
        gallery_id,
        NEWER_VERSION,
        site_pages > local && local > 0,
    )
}

/// A link was entered by hand: no longer skipped.
pub fn linked_by_hand(conn: &Connection, gallery_id: i64) -> Result<()> {
    set(conn, gallery_id, LINKED_BY_HAND, true)?;
    set(conn, gallery_id, AUTO_MATCHED, false)?;
    set(conn, gallery_id, SKIPPED, false)
}

/// The last link was removed: nothing is linked by hand any more, nor does a page count disagree.
pub fn unlinked(conn: &Connection, gallery_id: i64) -> Result<()> {
    conn.execute(
        "UPDATE galleries SET site_pages=0 WHERE id=?1",
        [gallery_id],
    )?;
    set(conn, gallery_id, LINKED_BY_HAND, false)?;
    set(conn, gallery_id, AUTO_MATCHED, false)?;
    set(conn, gallery_id, PAGE_MISMATCH, false)?;
    set(conn, gallery_id, NEWER_VERSION, false)
}

/// Review settled. `skipped`: "None of these" without a link.
/// The lookup matched it on its own.
pub fn auto_matched(conn: &Connection, gallery_id: i64) -> Result<()> {
    set(conn, gallery_id, AUTO_MATCHED, true)
}

pub fn reviewed(conn: &Connection, gallery_id: i64, skipped: bool) -> Result<()> {
    set(conn, gallery_id, REVIEWED, true)?;
    set(conn, gallery_id, AUTO_MATCHED, false)?;
    set(conn, gallery_id, SKIPPED, skipped)
}
