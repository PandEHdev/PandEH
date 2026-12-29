//! Tag highlighting: tagsets of per-tag colour, weight (-99 to 99 as on
//! E-Hentai's My Tags, and 100, which only categories get on their own), "hidden" and "watched".
//!
//! Highlighted tags are drawn in their colour and ordered by weight, heaviest
//! first; negative weights go after unflagged tags. A tag with no colour of its
//! own takes its tagset's, else blue, or red when hidden or weighted below zero. A hidden tag keeps every gallery carrying it out of the library
//! lists. Only enabled tagsets count; when a tag appears in several, the
//! entry with the highest weight wins. Gallery categories are highlighted first in their
//! usual colours without any tagset; a new tagset starts with them, to recolour.

use crate::tags;
use anyhow::Result;
use rusqlite::{params, Connection};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tagset {
    pub id: i64,
    pub name: String,
    pub enabled: bool,
    /// Default colour for tags in this set that have none of their own ("" = no colour).
    pub color: String,
    pub count: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Style {
    pub tag_id: i64,
    pub namespace: String,
    pub name: String,
    /// "#RRGGBB", or "" to use the tagset's default.
    pub color: String,
    pub weight: i64,
    pub hidden: bool,
    /// Watched on E-Hentai (kept from an import; nothing here depends on it yet).
    pub watched: bool,
}

impl Style {
    pub fn label(&self) -> String {
        tags::label(&self.namespace, &self.name)
    }
}

pub const MIN_WEIGHT: i64 = -99;
/// One above E-Hentai's 99: the weight categories get, so they come first whatever a
/// tagset imported from the site weighs (still changeable).
pub const MAX_WEIGHT: i64 = 100;
pub const CATEGORY_WEIGHT: i64 = MAX_WEIGHT;
/// A new entry's weight, as on E-Hentai.
pub const DEFAULT_WEIGHT: i64 = 10;

/// The colour of a flagged tag with none of its own and no tagset colour (as on E-Hentai).
pub fn default_color(weight: i64, hidden: bool) -> [u8; 3] {
    if hidden || weight < 0 {
        [0xFF, 0x66, 0x66]
    } else {
        [0x33, 0x77, 0xFF]
    }
}

/// How a flagged tag is drawn, as E-Hentai draws it: (text, border, gradient
/// centre, gradient edge). Dark text on bright colours, light on dark; the
/// gradient runs between the colour and a shade 32 steps darker.
pub fn chip_colors(c: [u8; 3]) -> ([u8; 3], [u8; 3], [u8; 3], [u8; 3]) {
    let dark = c.map(|v| v.saturating_sub(32));
    let bright = 0.299 * c[0] as f64 + 0.587 * c[1] as f64 + 0.114 * c[2] as f64 > 151.0;
    if bright {
        ([0x09; 3], c, c, dark)
    } else {
        ([0xF1; 3], dark, dark, c)
    }
}

/// "#RRGGBB" (or "RRGGBB") to RGB.
pub fn parse_color(s: &str) -> Option<[u8; 3]> {
    let hex = s.trim().trim_start_matches('#');
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

pub fn format_color(c: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

pub fn tagsets(conn: &Connection) -> Result<Vec<Tagset>> {
    let mut st = conn.prepare_cached(
        "SELECT t.id, t.name, t.enabled, t.color, (SELECT COUNT(*) FROM tag_styles s WHERE s.tagset_id=t.id) FROM tagsets t ORDER BY t.id",
    )?;
    let rows = st.query_map([], |r| {
        Ok(Tagset {
            id: r.get(0)?,
            name: r.get(1)?,
            enabled: r.get::<_, i64>(2)? != 0,
            color: r.get(3)?,
            count: r.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn create_tagset(conn: &Connection, name: &str) -> Result<i64> {
    conn.execute(
        "INSERT OR IGNORE INTO tagsets(name) VALUES (?1)",
        [name.trim()],
    )?;
    Ok(
        conn.query_row("SELECT id FROM tagsets WHERE name=?1", [name.trim()], |r| {
            r.get(0)
        })?,
    )
}

pub fn update_tagset(
    conn: &Connection,
    id: i64,
    name: &str,
    enabled: bool,
    color: &str,
) -> Result<()> {
    let color = parse_color(color).map(format_color).unwrap_or_default();
    conn.execute(
        "UPDATE tagsets SET name=?2, enabled=?3, color=?4 WHERE id=?1",
        params![id, name.trim(), enabled as i64, color],
    )?;
    Ok(())
}

pub fn delete_tagset(conn: &Connection, id: i64) -> Result<()> {
    conn.execute("DELETE FROM tagsets WHERE id=?1", [id])?;
    Ok(())
}

pub fn styles(conn: &Connection, tagset: i64) -> Result<Vec<Style>> {
    let mut st = conn.prepare_cached(
        "SELECT s.tag_id, t.namespace, t.name, s.color, s.weight, s.hidden, s.watched FROM tag_styles s JOIN tags t ON t.id=s.tag_id
         WHERE s.tagset_id=?1 ORDER BY s.weight DESC, t.namespace, t.name",
    )?;
    let rows = st.query_map([tagset], |r| {
        Ok(Style {
            tag_id: r.get(0)?,
            namespace: r.get(1)?,
            name: r.get(2)?,
            color: r.get(3)?,
            weight: r.get(4)?,
            hidden: r.get::<_, i64>(5)? != 0,
            watched: r.get::<_, i64>(6)? != 0,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Add or change a tag's entry in a tagset. The tag need not be in use yet.
pub fn set_style(
    conn: &Connection,
    tagset: i64,
    tag: &str,
    color: &str,
    weight: i64,
    hidden: bool,
) -> Result<()> {
    let (ns, name) = tags::split(tag);
    if name.is_empty() {
        return Ok(());
    }
    conn.execute(
        "INSERT OR IGNORE INTO tags(namespace, name) VALUES (?1, ?2)",
        params![ns, name],
    )?;
    let color = parse_color(color).map(format_color).unwrap_or_default();
    // One entry, for exactly what was written. Written without a namespace
    // ("english"), it covers that name in every namespace when tags are shown
    // (see `effective`), including tags that appear later.
    conn.execute(
        "INSERT INTO tag_styles(tagset_id, tag_id, color, weight, hidden)
         SELECT ?1, id, ?4, ?5, ?6 FROM tags WHERE name=?3 AND namespace=?2
         ON CONFLICT(tagset_id, tag_id) DO UPDATE SET color=excluded.color, weight=excluded.weight, hidden=excluded.hidden",
        params![tagset, ns, name, color, weight.clamp(MIN_WEIGHT, MAX_WEIGHT), hidden as i64],
    )?;
    Ok(())
}

/// The tags a namespace-less entry for `name` covers right now: (label, galleries
/// carrying it), most used first. Tags no gallery carries are left out.
pub fn covered_by(conn: &Connection, name: &str) -> Result<Vec<(String, i64)>> {
    let mut st = conn.prepare_cached(
        "SELECT t.namespace, t.name, COUNT(*) AS n FROM tags t JOIN gallery_tags gt ON gt.tag_id=t.id
         WHERE t.name=?1 AND t.namespace<>'' GROUP BY t.id ORDER BY n DESC, t.namespace",
    )?;
    let rows = st.query_map([name], |r| {
        Ok((
            tags::label(&r.get::<_, String>(0)?, &r.get::<_, String>(1)?),
            r.get(2)?,
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn set_watched(conn: &Connection, tagset: i64, tag_id: i64, watched: bool) -> Result<()> {
    conn.execute(
        "UPDATE tag_styles SET watched=?3 WHERE tagset_id=?1 AND tag_id=?2",
        params![tagset, tag_id, watched as i64],
    )?;
    Ok(())
}

pub fn delete_style(conn: &Connection, tagset: i64, tag_id: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM tag_styles WHERE tagset_id=?1 AND tag_id=?2",
        params![tagset, tag_id],
    )?;
    Ok(())
}

/// How a tag is shown, after combining the enabled tagsets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Effective {
    pub color: Option<[u8; 3]>,
    pub weight: i64,
    pub hidden: bool,
}

pub fn effective(conn: &Connection) -> Result<HashMap<i64, Effective>> {
    // An entry without a namespace covers every tag of that name ("english" covers
    // "language:english"), unless the same tagset has an entry for that exact tag.
    // Matched here, when shown, so tags that appear later are covered too.
    let mut st = conn.prepare_cached(
        "SELECT t2.id, s.color, ts.color, s.weight, s.hidden FROM tag_styles s
         JOIN tagsets ts ON ts.id=s.tagset_id JOIN tags t ON t.id=s.tag_id
         JOIN tags t2 ON t2.id=t.id OR (t.namespace='' AND t2.name=t.name)
         WHERE ts.enabled=1 AND (t2.id=t.id OR NOT EXISTS (SELECT 1 FROM tag_styles x WHERE x.tagset_id=s.tagset_id AND x.tag_id=t2.id))
         ORDER BY s.weight",
    )?;
    let mut out = HashMap::new();
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        let (own, set): (String, String) = (r.get(1)?, r.get(2)?);
        let (weight, hidden): (i64, bool) = (r.get(3)?, r.get::<_, i64>(4)? != 0);
        let e = Effective {
            color: Some(
                parse_color(&own)
                    .or_else(|| parse_color(&set))
                    .unwrap_or(default_color(weight, hidden)),
            ),
            weight,
            hidden,
        };
        // Rows come lightest first, so the heaviest entry for a tag is the one that stays.
        let hidden = out
            .get(&r.get::<_, i64>(0)?)
            .is_some_and(|p: &Effective| p.hidden)
            || e.hidden;
        out.insert(r.get(0)?, Effective { hidden, ..e });
    }
    // Categories always show, first and in E-Hentai's colours, as on the site: whichever
    // tagsets are on. An enabled tagset's own entry for one (a colour, a weight) wins.
    let mut st = conn.prepare_cached("SELECT id, name FROM tags WHERE namespace='category'")?;
    for row in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
        let (id, name) = row?;
        out.entry(id).or_insert(Effective {
            color: Some(category_color(&name)),
            weight: CATEGORY_WEIGHT,
            hidden: false,
        });
    }
    Ok(out)
}

/// SQL condition (for galleries aliased `g`) that leaves out galleries carrying a hidden tag.
/// A gallery's tag matches an entry for itself, or one without a namespace for its name.
/// (Driven from the few hidden entries, so the whole tag table is never walked.)
pub const NOT_HIDDEN: &str = "g.id NOT IN (SELECT gt.gallery_id FROM tag_styles s JOIN tagsets ts ON ts.id=s.tagset_id \
     JOIN tags st ON st.id=s.tag_id JOIN tags gtag ON gtag.id=st.id OR (st.namespace='' AND gtag.name=st.name) \
     JOIN gallery_tags gt ON gt.tag_id=gtag.id WHERE s.hidden=1 AND ts.enabled=1)";

/// SQL expression: 1 when gallery `g` carries a highlighted (not hidden) tag.
pub const HAS_HIGHLIGHT: &str = "EXISTS(SELECT 1 FROM gallery_tags gt JOIN tags gtag ON gtag.id=gt.tag_id \
     JOIN tags st ON st.id=gtag.id OR (st.namespace='' AND st.name=gtag.name) JOIN tag_styles s ON s.tag_id=st.id \
     JOIN tagsets ts ON ts.id=s.tagset_id WHERE gt.gallery_id=g.id AND ts.enabled=1 AND s.hidden=0)";

/// One tagset as read from E-Hentai's My Tags.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportedSet {
    pub name: String,
    pub enabled: bool,
    /// "#RRGGBB" or "".
    pub color: String,
    pub tags: Vec<ImportedTag>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImportedTag {
    /// "namespace:name".
    pub tag: String,
    pub color: String,
    pub weight: i64,
    pub hidden: bool,
    pub watched: bool,
}

/// Bring imported tagsets in: each replaces the tagset of the same name (made
/// if there is none), so importing again mirrors the site. Returns the tags written.
pub fn import_sets(conn: &mut Connection, sets: &[ImportedSet]) -> Result<usize> {
    let tx = conn.transaction()?;
    let mut n = 0;
    for set in sets {
        let id = create_tagset(&tx, &set.name)?;
        update_tagset(&tx, id, &set.name, set.enabled, &set.color)?;
        // The site has no categories in My Tags: the ones this tagset has stay, as they were set.
        tx.execute("DELETE FROM tag_styles WHERE tagset_id=?1 AND tag_id NOT IN (SELECT id FROM tags WHERE namespace='category')", [id])?;
        for t in &set.tags {
            set_style(&tx, id, &t.tag, &t.color, t.weight, t.hidden)?;
            if t.watched {
                let (ns, name) = tags::split(&t.tag);
                let tag_id: i64 = tx.query_row(
                    "SELECT id FROM tags WHERE namespace=?1 AND name=?2",
                    params![ns, name],
                    |r| r.get(0),
                )?;
                set_watched(&tx, id, tag_id, true)?;
            }
            n += 1;
        }
    }
    tx.commit()?;
    Ok(n)
}

/// The colour of a gallery category, as E-Hentai shows them. Categories other
/// sites use, and galleries with none ("uncategorized"), are grey.
pub fn category_color(name: &str) -> [u8; 3] {
    match name.trim().to_lowercase().replace(['-', '_'], " ").as_str() {
        "doujinshi" => [0x9e, 0x27, 0x20],
        "manga" => [0xdb, 0x6c, 0x24],
        "artist cg" | "artistcg" => [0xd3, 0x8f, 0x1d],
        "game cg" | "gamecg" => [0x61, 0x7c, 0x63],
        "western" => [0xab, 0x9f, 0x60],
        "non h" | "nonh" => [0x5f, 0xa9, 0xcf],
        "image set" | "imageset" => [0x32, 0x5c, 0xa2],
        "cosplay" => [0x6a, 0x32, 0xa2],
        "asian porn" | "asianporn" => [0xa2, 0x32, 0x82],
        "misc" => [0x77, 0x77, 0x77],
        _ => [0x4a, 0x4f, 0x57],
    }
}

/// The category shown for galleries that have none (from sites without
/// categories). `category:uncategorized` finds them in searches.
pub const UNCATEGORIZED: &str = "uncategorized";

/// E-Hentai's gallery categories, as they are stored, plus "uncategorized".
pub const CATEGORIES: &[&str] = &[
    "doujinshi",
    "manga",
    "artist cg",
    "game cg",
    "western",
    "non-h",
    "image set",
    "cosplay",
    "asian porn",
    "misc",
    UNCATEGORIZED,
];

/// Add every category (E-Hentai's, any others in the library, and
/// "uncategorized") to a tagset in its usual colour, so it can be recoloured
/// there. Categories the tagset already has are left as they are. Returns how
/// many were added.
pub fn add_categories(conn: &Connection, tagset: i64) -> Result<usize> {
    let mut names: Vec<String> = CATEGORIES.iter().map(|s| s.to_string()).collect();
    let mut st =
        conn.prepare("SELECT name FROM tags WHERE namespace='category' AND count>0 ORDER BY name")?;
    for n in st.query_map([], |r| r.get::<_, String>(0))?.flatten() {
        if !names.contains(&n) {
            names.push(n);
        }
    }
    let mut added = 0;
    for n in names {
        let have: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM tag_styles s JOIN tags t ON t.id=s.tag_id WHERE s.tagset_id=?1 AND t.namespace='category' AND t.name=?2)",
            params![tagset, n],
            |r| r.get(0),
        )?;
        if !have {
            set_style(
                conn,
                tagset,
                &format!("category:{n}"),
                &format_color(category_color(&n)),
                CATEGORY_WEIGHT,
                false,
            )?;
            added += 1;
        }
    }
    Ok(added)
}

/// An entry just as `add_categories` makes it.
pub fn is_usual_category(s: &Style) -> bool {
    s.namespace == "category"
        && parse_color(&s.color) == Some(category_color(&s.name))
        && s.weight == CATEGORY_WEIGHT
        && !s.hidden
        && !s.watched
}

/// The id of the `category:uncategorized` tag, once a tagset has given it a style.
pub fn uncategorized_id(conn: &Connection) -> Option<i64> {
    conn.query_row(
        "SELECT id FROM tags WHERE namespace='category' AND name=?1",
        [UNCATEGORIZED],
        |r| r.get(0),
    )
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chips_are_coloured_as_on_the_site() {
        // From the site's own My Tags page: white, and #745EFF.
        assert_eq!(
            chip_colors([0xFF, 0xFF, 0xFF]),
            ([0x09; 3], [0xFF; 3], [0xFF; 3], [0xDF; 3])
        );
        assert_eq!(
            chip_colors([0x74, 0x5E, 0xFF]),
            (
                [0xF1; 3],
                [0x54, 0x3E, 0xDF],
                [0x54, 0x3E, 0xDF],
                [0x74, 0x5E, 0xFF]
            )
        );
        assert_eq!(default_color(10, false), [0x33, 0x77, 0xFF]);
        assert_eq!(default_color(-5, false), [0xFF, 0x66, 0x66]);
        assert_eq!(default_color(10, true), [0xFF, 0x66, 0x66]);
    }
}
