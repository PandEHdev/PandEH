//! Namespaced tags. Names are stored normalized (lowercase, spaces instead
//! of underscores) so lookups are exact index hits.

use anyhow::Result;
use rusqlite::{params, Connection};

pub const SOURCE_IMPORTED: i64 = 0;
pub const SOURCE_USER: i64 = 1;

/// Namespaces the search box recognizes before a colon.
/// The source site's namespaces (per the EHWiki Namespace page), plus the two this app adds.
pub const NAMESPACES: &[&str] = &[
    "artist",
    "character",
    "cosplayer",
    "female",
    "group",
    "language",
    "location",
    "male",
    "mixed",
    "other",
    "parody",
    "reclass",
    "temp",
    "category",
    "misc",
    "internal",
    // The event a gallery came out at (C105), read from the name; the favorite category on the site.
    "event",
    "favcat",
    // Who uploaded it on the site (E-Hentai, Koakuma): the first uploader keeps a gallery current.
    "uploader",
    // Who translated it, set by hand where the name does not say (groups.rs).
    "translator",
];

/// Expand the site's short and alternate prefixes (`f:` for `female:`, `circle:` for `group:` …).
pub fn expand_namespace(ns: &str) -> &str {
    match ns {
        "a" => "artist",
        "c" | "char" => "character",
        "cos" => "cosplayer",
        "f" => "female",
        "g" | "circle" => "group",
        "l" | "lang" => "language",
        "loc" => "location",
        "m" => "male",
        "x" => "mixed",
        "o" => "other",
        "p" | "series" => "parody",
        "r" => "reclass",
        "cat" => "category",
        // The program's own tags (internal:skipped, internal:reviewed …).
        "peh" => "internal",
        other => other,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub id: i64,
    pub namespace: String,
    pub name: String,
    pub source: i64,
}

impl Tag {
    pub fn label(&self) -> String {
        label(&self.namespace, &self.name)
    }
}

pub fn label(namespace: &str, name: &str) -> String {
    if namespace.is_empty() {
        name.to_string()
    } else {
        format!("{namespace}:{name}")
    }
}

/// Lowercase, underscores to spaces, whitespace collapsed.
pub fn normalize(s: &str) -> String {
    s.replace('_', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Publishers the sites name differently, as (another site's name, the name kept): chaika's
/// Reason gives a short form, HentaiNexus and Koakuma the publisher's own name.
pub const PUBLISHER_NAMES: &[(&str, &str)] = &[("irodori", "irodori comics")];

/// A publisher's name as kept: the same publisher under one name, whichever site named it.
pub fn publisher_name(name: &str) -> String {
    let name = normalize(name);
    PUBLISHER_NAMES
        .iter()
        .find(|(other, _)| *other == name)
        .map_or(name, |(_, kept)| kept.to_string())
}

/// A tag's namespace and name as kept (normalized; a publisher under its one name).
fn canonical(namespace: &str, name: &str) -> (String, String) {
    let ns = expand_namespace(&normalize(namespace)).to_string();
    let name = if ns == "publisher" {
        publisher_name(name)
    } else {
        normalize(name)
    };
    (ns, name)
}

/// Publisher tags kept under another site's name before [`PUBLISHER_NAMES`] named them as
/// one: their galleries (and the tag's styles, where the kept name has none) move to the
/// kept name, and the other goes.
pub fn merge_publisher_names(conn: &Connection) -> Result<()> {
    use rusqlite::OptionalExtension;
    for (other, kept) in PUBLISHER_NAMES {
        let Some(from): Option<i64> = conn
            .query_row(
                "SELECT id FROM tags WHERE namespace='publisher' AND name=?1",
                [other],
                |r| r.get(0),
            )
            .optional()?
        else {
            continue;
        };
        conn.execute(
            "INSERT OR IGNORE INTO tags(namespace, name) VALUES ('publisher', ?1)",
            [kept],
        )?;
        let to: i64 = conn.query_row(
            "SELECT id FROM tags WHERE namespace='publisher' AND name=?1",
            [kept],
            |r| r.get(0),
        )?;
        conn.execute(
            "INSERT OR IGNORE INTO gallery_tags(gallery_id, tag_id, source, site) SELECT gallery_id, ?2, source, site FROM gallery_tags WHERE tag_id=?1",
            params![from, to],
        )?;
        conn.execute(
            "UPDATE OR IGNORE tag_styles SET tag_id=?2 WHERE tag_id=?1",
            params![from, to],
        )?;
        conn.execute("DELETE FROM gallery_tags WHERE tag_id=?1", [from])?;
        conn.execute("DELETE FROM tag_styles WHERE tag_id=?1", [from])?;
        conn.execute("DELETE FROM tags WHERE id=?1", [from])?;
    }
    Ok(())
}

/// Split `namespace:name`; no colon means an un-namespaced tag.
pub fn split(s: &str) -> (String, String) {
    match s.split_once(':') {
        Some((ns, name)) => (
            expand_namespace(&normalize(ns)).to_string(),
            normalize(name),
        ),
        None => (String::new(), normalize(s)),
    }
}

/// Attach a tag to a gallery, creating the tag if needed. An existing link is
/// left alone, so an import never overwrites (or re-flags) a manual edit.
pub fn add(
    conn: &Connection,
    gallery_id: i64,
    namespace: &str,
    name: &str,
    source: i64,
) -> Result<()> {
    let (namespace, name) = canonical(namespace, name);
    if name.is_empty() {
        return Ok(());
    }
    conn.prepare_cached("INSERT OR IGNORE INTO tags(namespace, name) VALUES (?1, ?2)")?
        .execute(params![namespace, name])?;
    conn.prepare_cached(
        "INSERT OR IGNORE INTO gallery_tags(gallery_id, tag_id, source)
         SELECT ?1, id, ?4 FROM tags WHERE namespace=?2 AND name=?3",
    )?
    .execute(params![gallery_id, namespace, name, source])?;
    Ok(())
}

/// Add a tag that came from a site's metadata, remembering which site.
pub fn add_from_site(
    conn: &Connection,
    gallery_id: i64,
    namespace: &str,
    name: &str,
    site: &str,
) -> Result<()> {
    let (ns, nm) = canonical(namespace, name);
    if ns.is_empty() {
        // A tag without a namespace (HentaiNexus, Koakuma's plain tags) the gallery already has
        // under one (female:glasses): the namespaced one says more, so this one is left out.
        let have: bool = conn
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE gt.gallery_id=?1 AND t.name=?2 AND t.namespace NOT IN ('', 'internal'))")?
            .query_row(params![gallery_id, nm], |r| r.get(0))?;
        if have {
            return Ok(());
        }
    } else if ns != "internal" {
        // And the other way round: a site's plain tag of the same name gives way to this one.
        conn.prepare_cached(
            "DELETE FROM gallery_tags WHERE gallery_id=?1 AND source=0 AND tag_id=(SELECT id FROM tags WHERE namespace='' AND name=?2)",
        )?
        .execute(params![gallery_id, nm])?;
    }
    add(conn, gallery_id, namespace, name, SOURCE_IMPORTED)?;
    let (namespace, name) = (ns, nm);
    conn.prepare_cached(
        "UPDATE gallery_tags SET site=?4 WHERE gallery_id=?1 AND source=0 AND site='' AND tag_id=(SELECT id FROM tags WHERE namespace=?2 AND name=?3)",
    )?
    .execute(params![gallery_id, namespace, name, site])?;
    Ok(())
}

/// Remove a gallery's tags: those from its sites (imported), or (`all`) every one, the
/// user's too; never the program's own internal ones. Returns how many went.
pub fn clear(conn: &Connection, gallery_id: i64, all: bool) -> Result<usize> {
    let only_site = if all { "" } else { " AND source=0" };
    Ok(conn.execute(
        &format!("DELETE FROM gallery_tags WHERE gallery_id=?1{only_site} AND tag_id IN (SELECT id FROM tags WHERE namespace <> 'internal')"),
        [gallery_id],
    )?)
}

pub fn remove(conn: &Connection, gallery_id: i64, tag_id: i64) -> Result<()> {
    conn.prepare_cached("DELETE FROM gallery_tags WHERE gallery_id=?1 AND tag_id=?2")?
        .execute(params![gallery_id, tag_id])?;
    Ok(())
}

pub fn for_gallery(conn: &Connection, gallery_id: i64) -> Result<Vec<Tag>> {
    let mut st = conn.prepare_cached(
        "SELECT t.id, t.namespace, t.name, gt.source FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id
         WHERE gt.gallery_id=?1 ORDER BY t.namespace, t.name",
    )?;
    let rows = st.query_map([gallery_id], |r| {
        Ok(Tag {
            id: r.get(0)?,
            namespace: r.get(1)?,
            name: r.get(2)?,
            source: r.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub namespace: String,
    pub name: String,
    /// Number of galleries carrying the tag.
    pub count: i64,
}

impl Suggestion {
    pub fn label(&self) -> String {
        label(&self.namespace, &self.name)
    }
}

/// The smallest string greater than every string starting with `prefix`.
fn prefix_end(prefix: &str) -> String {
    format!("{prefix}\u{10FFFF}")
}

/// Autocomplete: tags whose name (or namespace) starts with the input, most used first.
pub fn suggest(conn: &Connection, input: &str, limit: usize) -> Result<Vec<Suggestion>> {
    let map = |r: &rusqlite::Row| {
        Ok(Suggestion {
            namespace: r.get(0)?,
            name: r.get(1)?,
            count: r.get(2)?,
        })
    };
    let mut out: Vec<Suggestion> = Vec::new();
    // `tag:name` means any namespace, as in search: suggest by name alone.
    if let Some(name) = input
        .split_once(':')
        .filter(|(ns, _)| normalize(ns) == "tag")
        .map(|(_, n)| normalize(n))
    {
        if name.is_empty() {
            return Ok(out);
        }
        let mut st = conn.prepare_cached("SELECT namespace, name, count FROM tags WHERE name>=?1 AND name<?2 AND count>0 ORDER BY count DESC, name LIMIT ?3")?;
        out.extend(
            st.query_map(params![name, prefix_end(&name), limit as i64], map)?
                .flatten(),
        );
        return Ok(out);
    }
    if let Some((ns, name)) = input.split_once(':') {
        // Short forms as search reads them: f: is female:, a: artist:, and so on.
        let (ns, name) = (
            expand_namespace(&normalize(ns)).to_string(),
            normalize(name),
        );
        // Categories: room for all of E-Hentai's ten and "uncategorized" below them.
        let limit = if ns == "category" {
            limit.max(crate::styles::CATEGORIES.len() + 2)
        } else {
            limit
        };
        let mut st = conn.prepare_cached(
            "SELECT namespace, name, count FROM tags WHERE namespace=?1 AND name>=?2 AND name<?3 AND count>0
             ORDER BY count DESC, name LIMIT ?4",
        )?;
        out.extend(
            st.query_map(params![ns, name, prefix_end(&name), limit as i64], map)?
                .flatten(),
        );
        // Galleries without a category are found as `category:uncategorized` (see search).
        let none = crate::styles::UNCATEGORIZED;
        if ns == "category"
            && none.starts_with(name.as_str())
            && !out.iter().any(|s| s.name == none)
        {
            let count: i64 = conn.query_row(
                &format!(
                    "SELECT COUNT(*) FROM galleries WHERE {}",
                    crate::search::UNCATEGORIZED
                ),
                [],
                |r| r.get(0),
            )?;
            if count > 0 {
                let entry = Suggestion {
                    namespace: "category".into(),
                    name: none.into(),
                    count,
                };
                // Typed toward it: first. Every category listed (nothing typed yet): last.
                if name.is_empty() {
                    out.push(entry);
                } else {
                    out.insert(0, entry);
                }
                out.truncate(limit);
            }
        }
    } else {
        let p = normalize(input);
        if p.is_empty() {
            return Ok(out);
        }
        let mut st = conn.prepare_cached(
            "SELECT namespace, name, count FROM tags WHERE name>=?1 AND name<?2 AND count>0 ORDER BY count DESC, name LIMIT ?3",
        )?;
        out.extend(
            st.query_map(params![p, prefix_end(&p), limit as i64], map)?
                .flatten(),
        );
        let mut st = conn.prepare_cached(
            "SELECT namespace, name, count FROM tags WHERE namespace>=?1 AND namespace<?2 AND count>0 ORDER BY count DESC, name LIMIT ?3",
        )?;
        out.extend(
            st.query_map(params![p, prefix_end(&p), limit as i64], map)?
                .flatten(),
        );
        out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
        out.dedup();
        out.truncate(limit);
    }
    Ok(out)
}

/// Suggestions for the search box: as [`suggest`], but a name typed without a namespace
/// (or after `tag:`) that is found in several namespaces, or with none, also gets an
/// any-namespace entry (namespace "", searched as `tag:name`) counting every gallery
/// with it under any namespace, listed before that name's namespaced entries.
pub fn suggest_for_search(conn: &Connection, input: &str, limit: usize) -> Result<Vec<Suggestion>> {
    let any_ns = match input.split_once(':') {
        None => true,
        Some((ns, _)) => normalize(ns) == "tag",
    };
    let found = suggest(conn, input, limit)?;
    if !any_ns {
        return Ok(found);
    }
    let mut count = conn.prepare_cached("SELECT COUNT(DISTINCT gt.gallery_id) FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE t.name=?1")?;
    let mut out: Vec<Suggestion> = Vec::new();
    for s in &found {
        let have_any = out
            .iter()
            .any(|o| o.namespace.is_empty() && o.name == s.name);
        let namespaces = found.iter().filter(|o| o.name == s.name).count();
        if !have_any && (namespaces >= 2 || s.namespace.is_empty()) {
            let n: i64 = count.query_row([&s.name], |r| r.get(0))?;
            out.push(Suggestion {
                namespace: String::new(),
                name: s.name.clone(),
                count: n,
            });
        }
        if !s.namespace.is_empty() {
            out.push(s.clone());
        }
    }
    out.truncate(limit);
    Ok(out)
}

pub fn set_favorite(conn: &Connection, gallery_id: i64, favorite: bool) -> Result<()> {
    conn.prepare_cached("UPDATE galleries SET favorite=?2 WHERE id=?1")?
        .execute(params![gallery_id, favorite as i64])?;
    Ok(())
}

/// Rating 0.5 to 5 in half stars; 0 clears it. Whole stars are stored as whole numbers.
pub fn set_rating(conn: &Connection, gallery_id: i64, rating: f64) -> Result<()> {
    let r = half_star(rating);
    if r.fract() == 0.0 {
        conn.prepare_cached("UPDATE galleries SET rating=?2 WHERE id=?1")?
            .execute(params![gallery_id, r as i64])?;
    } else {
        conn.prepare_cached("UPDATE galleries SET rating=?2 WHERE id=?1")?
            .execute(params![gallery_id, r])?;
    }
    Ok(())
}

/// A rating rounded to the nearest half star, 0 to 5.
pub fn half_star(rating: f64) -> f64 {
    if rating.is_finite() {
        ((rating * 2.0).round() / 2.0).clamp(0.0, 5.0)
    } else {
        0.0
    }
}

/// "4" or "3.5".
pub fn rating_text(rating: f64) -> String {
    if rating.fract() == 0.0 {
        format!("{rating:.0}")
    } else {
        format!("{rating:.1}")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedSearch {
    pub id: i64,
    pub name: String,
    pub query: String,
}

pub fn saved_searches(conn: &Connection) -> Result<Vec<SavedSearch>> {
    let mut st =
        conn.prepare_cached("SELECT id, name, query FROM saved_searches ORDER BY position, id")?;
    let rows = st.query_map([], |r| {
        Ok(SavedSearch {
            id: r.get(0)?,
            name: r.get(1)?,
            query: r.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn save_search(conn: &Connection, name: &str, query: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO saved_searches(name, query, position) VALUES (?1, ?2, (SELECT COALESCE(MAX(position), 0) + 1 FROM saved_searches))
         ON CONFLICT(name) DO UPDATE SET query=excluded.query",
        params![name, query],
    )?;
    Ok(())
}

pub fn delete_saved_search(conn: &Connection, id: i64) -> Result<()> {
    conn.execute("DELETE FROM saved_searches WHERE id=?1", [id])?;
    Ok(())
}

/// Attach one tag to many galleries (bulk edit), in one transaction.
pub fn add_many(
    conn: &mut Connection,
    galleries: &[i64],
    namespace: &str,
    name: &str,
) -> Result<()> {
    let tx = conn.transaction()?;
    for g in galleries {
        add(&tx, *g, namespace, name, SOURCE_USER)?;
    }
    tx.commit()?;
    Ok(())
}

/// Remove one tag from many galleries (bulk edit).
pub fn remove_many(
    conn: &mut Connection,
    galleries: &[i64],
    namespace: &str,
    name: &str,
) -> Result<()> {
    let (namespace, name) = (
        expand_namespace(&normalize(namespace)).to_string(),
        normalize(name),
    );
    let tx = conn.transaction()?;
    {
        let mut st = tx.prepare_cached(
            "DELETE FROM gallery_tags WHERE gallery_id=?1 AND tag_id=(SELECT id FROM tags WHERE namespace=?2 AND name=?3)",
        )?;
        for g in galleries {
            st.execute(params![g, namespace, name])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// Namespaces with the number of tags in use in each.
pub fn namespaces(conn: &Connection) -> Result<Vec<(String, i64)>> {
    let mut st = conn.prepare_cached(
        "SELECT namespace, COUNT(*) FROM tags WHERE count>0 GROUP BY namespace ORDER BY namespace",
    )?;
    let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Tags for the tag manager: optionally one namespace, optionally containing `filter`, most used first.
pub fn browse(
    conn: &Connection,
    namespace: Option<&str>,
    filter: &str,
    limit: usize,
) -> Result<Vec<(i64, Suggestion)>> {
    let needle = normalize(filter);
    let mut st = conn.prepare_cached(
        "SELECT id, namespace, name, count FROM tags
         WHERE count>0 AND (?1 IS NULL OR namespace=?1) AND instr(name, ?2)>0
         ORDER BY count DESC, name LIMIT ?3",
    )?;
    let rows = st.query_map(params![namespace, needle, limit as i64], |r| {
        Ok((
            r.get(0)?,
            Suggestion {
                namespace: r.get(1)?,
                name: r.get(2)?,
                count: r.get(3)?,
            },
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Rename a tag. If the new name already exists the two are merged.
pub fn rename(conn: &mut Connection, tag_id: i64, namespace: &str, name: &str) -> Result<()> {
    use rusqlite::OptionalExtension;
    let (namespace, name) = (
        expand_namespace(&normalize(namespace)).to_string(),
        normalize(name),
    );
    if name.is_empty() {
        return Ok(());
    }
    let tx = conn.transaction()?;
    let existing: Option<i64> = tx
        .query_row(
            "SELECT id FROM tags WHERE namespace=?1 AND name=?2",
            params![namespace, name],
            |r| r.get(0),
        )
        .optional()?;
    match existing {
        Some(target) if target == tag_id => {}
        Some(target) => {
            tx.execute(
                "INSERT OR IGNORE INTO gallery_tags(gallery_id, tag_id, source) SELECT gallery_id, ?2, source FROM gallery_tags WHERE tag_id=?1",
                params![tag_id, target],
            )?;
            tx.execute("DELETE FROM gallery_tags WHERE tag_id=?1", [tag_id])?;
            tx.execute("DELETE FROM tags WHERE id=?1", [tag_id])?;
        }
        None => {
            tx.execute(
                "UPDATE tags SET namespace=?2, name=?3 WHERE id=?1",
                params![tag_id, namespace, name],
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// Delete a tag everywhere.
pub fn delete(conn: &mut Connection, tag_id: i64) -> Result<()> {
    let tx = conn.transaction()?;
    tx.execute("DELETE FROM gallery_tags WHERE tag_id=?1", [tag_id])?;
    tx.execute("DELETE FROM tags WHERE id=?1", [tag_id])?;
    tx.commit()?;
    Ok(())
}

/// Mark galleries unread (progress cleared) or read (finished).
pub fn set_read_state(conn: &mut Connection, galleries: &[i64], unread: bool) -> Result<()> {
    let tx = conn.transaction()?;
    {
        let mut st = if unread {
            tx.prepare_cached(
                "UPDATE galleries SET finished=0, last_read_at=NULL, last_page=0 WHERE id=?1",
            )?
        } else {
            tx.prepare_cached("UPDATE galleries SET finished=1, last_read_at=COALESCE(last_read_at, ?2) WHERE id=?1")?
        };
        for g in galleries {
            if unread {
                st.execute(params![g])?;
            } else {
                st.execute(params![g, crate::now_ms()])?;
            }
        }
    }
    tx.commit()?;
    Ok(())
}

/// Start these galleries from the first page next time; whether they are finished, when
/// they were last read and how often stay as they are.
pub fn reset_page(conn: &Connection, gallery: i64) -> Result<()> {
    conn.prepare_cached("UPDATE galleries SET last_page=0 WHERE id=?1")?
        .execute([gallery])?;
    Ok(())
}

/// Set a title by hand; it then survives renames and re-imports.
pub fn set_title(conn: &Connection, gallery_id: i64, title: &str) -> Result<()> {
    conn.execute(
        "UPDATE galleries SET display_title=?2, title_source=1 WHERE id=?1",
        params![gallery_id, title.trim()],
    )?;
    Ok(())
}
