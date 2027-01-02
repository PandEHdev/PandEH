//! Read queries used by the UI. Everything here is index-backed; nothing
//! touches the filesystem.

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension, Row};

#[derive(Clone, Debug)]
pub struct GalleryRow {
    pub id: i64,
    pub root_id: i64,
    pub path: String,
    pub kind: i64,
    pub folder_name: String,
    pub title: String,
    pub fingerprint: String,
    pub page_count: i64,
    pub cover_page: i64,
    pub size_bytes: i64,
    pub added_at: i64,
    pub last_read_at: Option<i64>,
    pub last_page: i64,
    pub read_count: i64,
    pub finished: bool,
    pub favorite: bool,
    /// Your rating, 0 (none) to 5 in half stars.
    pub rating: f64,
    /// The linked site's average rating as of its last update, 0 when not known.
    pub site_rating: f64,
    pub missing: bool,
    /// The title was edited by hand (so it is shown even when full folder names are on).
    pub title_edited: bool,
    /// The linked gallery's Japanese title on its site (whole, with its brackets), or "".
    pub title_jpn: String,
}

pub const GALLERY_COLS: &str = "id, root_id, path, kind, folder_name, display_title, fingerprint, page_count, cover_page, \
     size_bytes, added_at, last_read_at, last_page, read_count, finished, favorite, rating, missing, title_source, site_title_jpn, site_rating";

pub fn gallery_from_row(r: &Row) -> rusqlite::Result<GalleryRow> {
    Ok(GalleryRow {
        id: r.get(0)?,
        root_id: r.get(1)?,
        path: r.get(2)?,
        kind: r.get(3)?,
        folder_name: r.get(4)?,
        title: r.get(5)?,
        fingerprint: r.get(6)?,
        page_count: r.get(7)?,
        cover_page: r.get(8)?,
        size_bytes: r.get(9)?,
        added_at: r.get(10)?,
        last_read_at: r.get(11)?,
        last_page: r.get(12)?,
        read_count: r.get(13)?,
        finished: r.get::<_, i64>(14)? != 0,
        favorite: r.get::<_, i64>(15)? != 0,
        rating: r.get(16)?,
        missing: r.get::<_, i64>(17)? != 0,
        title_edited: r.get::<_, i64>(18)? != 0,
        title_jpn: r.get(19)?,
        site_rating: r.get(20)?,
    })
}

#[derive(Clone, Debug)]
pub struct PageRow {
    pub idx: i64,
    pub filename: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub size_bytes: i64,
    pub mtime: i64,
}

pub fn gallery(conn: &Connection, id: i64) -> Result<Option<GalleryRow>> {
    Ok(conn
        .prepare_cached(&format!("SELECT {GALLERY_COLS} FROM galleries WHERE id=?1"))?
        .query_row([id], gallery_from_row)
        .optional()?)
}

pub fn pages(conn: &Connection, gallery_id: i64) -> Result<Vec<PageRow>> {
    let mut st = conn.prepare_cached(
        "SELECT idx, filename, width, height, size_bytes, mtime FROM pages WHERE gallery_id=?1 ORDER BY idx",
    )?;
    let rows = st.query_map([gallery_id], |r| {
        Ok(PageRow {
            idx: r.get(0)?,
            filename: r.get(1)?,
            width: r.get(2)?,
            height: r.get(3)?,
            size_bytes: r.get(4)?,
            mtime: r.get(5)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn count_galleries(conn: &Connection) -> Result<i64> {
    Ok(
        conn.query_row("SELECT COUNT(*) FROM galleries WHERE missing=0", [], |r| {
            r.get(0)
        })?,
    )
}

/// One keyset page of the library, newest first. `after` is the
/// (added_at, id) of the last row of the previous page.
pub fn list_newest(
    conn: &Connection,
    after: Option<(i64, i64)>,
    limit: i64,
) -> Result<Vec<GalleryRow>> {
    let (a, i) = after.unwrap_or((i64::MAX, i64::MAX));
    let mut st = conn.prepare_cached(&format!(
        "SELECT {GALLERY_COLS} FROM galleries WHERE missing=0 AND (added_at, id) < (?1, ?2)
         ORDER BY added_at DESC, id DESC LIMIT ?3"
    ))?;
    let rows = st.query_map(params![a, i, limit], gallery_from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The gallery after (`forward`) or before the given one in newest-first order.
pub fn neighbor_newest(
    conn: &Connection,
    added_at: i64,
    id: i64,
    forward: bool,
) -> Result<Option<i64>> {
    let sql = if forward {
        "SELECT id FROM galleries WHERE missing=0 AND (added_at, id) < (?1, ?2) ORDER BY added_at DESC, id DESC LIMIT 1"
    } else {
        "SELECT id FROM galleries WHERE missing=0 AND (added_at, id) > (?1, ?2) ORDER BY added_at ASC, id ASC LIMIT 1"
    };
    Ok(conn
        .prepare_cached(sql)?
        .query_row(params![added_at, id], |r| r.get(0))
        .optional()?)
}

pub fn random_gallery(conn: &Connection) -> Result<Option<i64>> {
    Ok(conn
        .prepare_cached("SELECT id FROM galleries WHERE missing=0 ORDER BY random() LIMIT 1")?
        .query_row([], |r| r.get(0))
        .optional()?)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    Added,
    Title,
    LastRead,
    Pages,
    Rating,
    Size,
    Random,
    /// The folder (or archive) name as it is on disk.
    Folder,
    Artist,
    /// Circle.
    Group,
    /// The manual order of the collection being viewed.
    Collection,
}

impl SortKey {
    pub const ALL: [SortKey; 10] = [
        SortKey::Added,
        SortKey::Title,
        SortKey::Folder,
        SortKey::Artist,
        SortKey::Group,
        SortKey::LastRead,
        SortKey::Pages,
        SortKey::Rating,
        SortKey::Size,
        SortKey::Random,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SortKey::Added => "Date added",
            SortKey::Title => "Title",
            SortKey::LastRead => "Last read",
            SortKey::Pages => "Page count",
            SortKey::Rating => "Rating",
            SortKey::Size => "Size",
            SortKey::Random => "Random shuffle",
            SortKey::Folder => "Folder name",
            SortKey::Artist => "Artist",
            SortKey::Group => "Circle",
            SortKey::Collection => "Collection order",
        }
    }

    fn column(self) -> &'static str {
        match self {
            SortKey::Added
            | SortKey::Random
            | SortKey::Collection
            | SortKey::Artist
            | SortKey::Group => "added_at",
            SortKey::Title => "display_title",
            SortKey::Folder => "folder_name",
            SortKey::LastRead => "last_read_at",
            SortKey::Pages => "page_count",

            SortKey::Rating => "rating",
            SortKey::Size => "size_bytes",
        }
    }
}

/// ORDER BY clause for a sort. Galleries without a value (no artist, never read)
/// go last in either direction; ties fall back to the title so the order is stable
/// and visibly sorted. "Title" is the title alone, whatever parts of the name are shown
/// around it (Folder name sorts by the whole name); by the Japanese title, [`list_rows`]
/// sorts by it itself.
///
/// Returns (WITH prefix, JOIN clause, ORDER BY list). Sorting by a tag reads each
/// gallery's first tag of that namespace from one pass over the tags, joined in;
/// a subquery per gallery took tens of seconds on a large library.
fn order_sql(sort: SortKey, dir: &str) -> (String, String, String) {
    let mut with = String::new();
    let mut join = String::new();
    let mut tag = |ns: &str| {
        with = format!("WITH sort_tag AS MATERIALIZED (SELECT gt.gallery_id AS gid, MIN(t.name) AS v FROM tags t JOIN gallery_tags gt ON gt.tag_id=t.id WHERE t.namespace='{ns}' GROUP BY gt.gallery_id) ");
        join = " LEFT JOIN sort_tag ON sort_tag.gid=g.id".to_string();
        "sort_tag.v".to_string()
    };
    let (expr, nulls_last) = match sort {
        SortKey::Artist => (tag("artist"), true),
        SortKey::Group => (tag("group"), true),
        SortKey::LastRead => ("g.last_read_at".to_string(), true),
        // Yours, else the site's (what `rating:` searches), ties by the site's.
        SortKey::Rating => (
            format!("{} {dir}, g.site_rating", crate::search::ANY_RATING),
            false,
        ),
        // As a shelf would: a name before the same one with a number, 2 before 10.
        SortKey::Title => ("title_key(g.display_title)".to_string(), false),
        SortKey::Folder => ("title_key(g.folder_name)".to_string(), false),
        other => (format!("g.{}", other.column()), false),
    };
    let nulls = if nulls_last {
        format!("{expr} IS NULL, ")
    } else {
        String::new()
    };
    // Then by title. Sorted by that already: not worked out a second time for every gallery.
    let then = match sort {
        SortKey::Title => String::new(),
        _ => format!(", title_key(g.display_title) {dir}"),
    };
    (
        with,
        join,
        format!("{nulls}{expr} {dir}{then}, g.display_title COLLATE NOCASE {dir}, g.id {dir}"),
    )
}

/// The text each gallery is sorted by, for jumping to a letter: the folder
/// name, the title, or its first artist or circle. Sorts that are not by text
/// (date, pages, …) jump by title.
pub fn jump_names(
    conn: &Connection,
    sort: SortKey,
    parts: crate::meta::TitleParts,
) -> Result<std::collections::HashMap<i64, String>> {
    // By the Japanese title, where there is one: by that title, alone.
    if sort == SortKey::Title && parts.japanese {
        let parts = crate::meta::TitleParts {
            japanese: true,
            ..crate::meta::TitleParts::NONE
        };
        let mut st = conn.prepare(
            "SELECT id, folder_name, display_title, title_source, site_title_jpn FROM galleries",
        )?;
        let rows = st.query_map([], |r| {
            let (folder, title, edited, jpn): (String, String, i64, String) =
                (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?);
            Ok((r.get(0)?, parts.shown(&folder, &title, edited != 0, &jpn)))
        })?;
        return Ok(rows.collect::<rusqlite::Result<_>>()?);
    }
    let sql = match sort {
        SortKey::Folder => "SELECT id, folder_name FROM galleries".to_string(),
        SortKey::Artist | SortKey::Group => {
            let ns = if sort == SortKey::Artist {
                "artist"
            } else {
                "group"
            };
            // One grouped pass over the tags: a subquery per gallery is slow on a large library.
            format!(
                "SELECT g.id, COALESCE(s.v, '') FROM galleries g LEFT JOIN
                   (SELECT gt.gallery_id AS gid, MIN(t.name) AS v FROM tags t JOIN gallery_tags gt ON gt.tag_id=t.id WHERE t.namespace='{ns}' GROUP BY gt.gallery_id) s ON s.gid=g.id"
            )
        }
        _ => "SELECT id, display_title FROM galleries".to_string(),
    };
    let mut st = conn.prepare(&sql)?;
    let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// What the library grid shows and in which order.
#[derive(Clone, Debug, PartialEq)]
pub struct ListSpec {
    pub sort: SortKey,
    pub desc: bool,
    /// Seed for `SortKey::Random`; the same seed gives the same shuffle.
    pub seed: u64,
    /// Search box text (see `search`).
    pub query: String,
    /// Quick filters, combined with the query.
    pub favorites_only: bool,
    pub status: Option<crate::search::Status>,
    pub min_rating: i64,
    /// Only newer versions of galleries you had (true), or only galleries new to you (false).
    pub updated: Option<bool>,
    /// Show only this collection.
    pub collection: Option<i64>,
    /// Show only this library folder (root).
    pub root: Option<i64>,
    /// Include galleries that carry a tag marked hidden in the tag highlights.
    pub show_hidden: bool,
    /// Include galleries the user hid (`internal:hidden`). A search for them does either way.
    pub show_hidden_galleries: bool,
    /// List every copy of a gallery group, not only the one that opens.
    pub show_grouped: bool,
}

impl Default for ListSpec {
    fn default() -> Self {
        ListSpec {
            sort: SortKey::Added,
            desc: true,
            seed: 1,
            query: String::new(),
            favorites_only: false,
            status: None,
            min_rating: 0,
            updated: None,
            collection: None,
            root: None,
            show_hidden: false,
            show_hidden_galleries: false,
            show_grouped: false,
        }
    }
}

impl ListSpec {
    /// The search itself asks for the galleries the user hid (`internal:hidden`), or for
    /// one gallery by its number, hidden or not.
    pub fn asks_for_hidden(&self) -> bool {
        use crate::search::Term;
        crate::search::parse(&self.query).iter().any(|(not, t)| {
            let hidden = matches!(t, Term::Tag { namespace: Some(ns), name, .. } if ns == crate::internal::NAMESPACE && name == crate::internal::HIDDEN);
            !not && (hidden || matches!(t, Term::Number(_)))
        })
    }

    /// Whether galleries the user hid are in the list.
    pub fn lists_hidden(&self) -> bool {
        self.show_hidden_galleries || self.asks_for_hidden()
    }

    /// WHERE clause (without the keyword) and parameters for galleries aliased `g`.
    pub fn where_sql(&self) -> (String, Vec<rusqlite::types::Value>) {
        use crate::search::{Cmp, Term};
        let mut terms = crate::search::parse(&self.query);
        if self.favorites_only {
            terms.push((false, Term::Favorite(true)));
        }
        if let Some(s) = self.status {
            terms.push((false, Term::Status(s)));
        }
        if self.min_rating > 0 {
            terms.push((
                false,
                Term::Rating(crate::search::Rated::Any, Cmp::Ge, self.min_rating * 100),
            ));
        }
        if let Some(updated) = self.updated {
            terms.push((!updated, Term::Marker(crate::status::Marker::UpdatedCopy)));
        }
        let (mut sql, mut params) = crate::search::conditions(&terms);
        if let Some(c) = self.collection {
            sql.push(
                "g.id IN (SELECT gallery_id FROM collection_items WHERE collection_id=?)"
                    .to_string(),
            );
            params.push(rusqlite::types::Value::Integer(c));
        }
        if let Some(r) = self.root {
            sql.push("g.root_id=?".to_string());
            params.push(rusqlite::types::Value::Integer(r));
        }
        if !self.show_hidden {
            sql.push(crate::styles::NOT_HIDDEN.to_string());
        }
        if !self.lists_hidden() {
            sql.push(format!("g.id NOT IN ({})", crate::internal::HIDDEN_IDS));
        }
        sql.insert(0, "g.missing=0".to_string());
        (sql.join(" AND "), params)
    }
}

/// The copies of gallery groups to leave out of these, as the spec says.
fn grouped_aside(
    conn: &Connection,
    spec: &ListSpec,
    listed: impl Iterator<Item = i64>,
) -> Result<std::collections::HashSet<i64>> {
    if spec.show_grouped {
        return Ok(Default::default());
    }
    crate::groups::aside(conn, listed)
}

/// The ordered ids of every gallery matching the spec. Run it off the UI thread.
pub fn list_ids(conn: &Connection, spec: &ListSpec) -> Result<Vec<i64>> {
    let dir = if spec.desc { "DESC" } else { "ASC" };
    let (cond, mut values) = spec.where_sql();
    let sql = match (spec.sort, spec.collection) {
        (SortKey::Collection, Some(c)) => {
            values.push(rusqlite::types::Value::Integer(c));
            format!("SELECT g.id FROM galleries g WHERE {cond} ORDER BY (SELECT position FROM collection_items ci WHERE ci.collection_id=? AND ci.gallery_id=g.id) {dir}, g.id {dir}")
        }
        _ => {
            let (with, join, order) = order_sql(spec.sort, dir);
            format!("{with}SELECT g.id FROM galleries g{join} WHERE {cond} ORDER BY {order}")
        }
    };
    let mut st = conn.prepare_cached(&sql)?;
    let mut ids: Vec<i64> = st
        .query_map(rusqlite::params_from_iter(values), |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let aside = grouped_aside(conn, spec, ids.iter().copied())?;
    ids.retain(|id| !aside.contains(id));
    if spec.sort == SortKey::Random {
        ids.sort_unstable();
        fastrand::Rng::with_seed(spec.seed).shuffle(&mut ids);
    }
    Ok(ids)
}

/// One entry of the library list, with what the list views need to lay rows out
/// without loading every gallery.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ListRow {
    pub id: i64,
    /// Estimated width of the shown title, in ems (multiples of the font size).
    pub em: f32,
    /// The gallery carries at least one highlighted tag.
    pub highlighted: bool,
}

/// Rough rendered width of a string in ems: wide (CJK) glyphs count 1, capitals
/// and digits a little over half, other letters about half.
pub fn text_em(s: &str) -> f32 {
    s.chars()
        .map(|c| match c {
            ' ' => 0.28,
            c if c as u32 >= 0x2E80 => 1.0,
            c if c.is_ascii_uppercase() || c.is_ascii_digit() => 0.64,
            'i' | 'l' | 'j' | 't' | 'f' | 'r' | '.' | ',' | '\'' | '!' | '|' | ':' | ';' => 0.34,
            'm' | 'w' | 'M' | 'W' => 0.84,
            _ => 0.54,
        })
        .sum()
}

/// Like [`list_ids`], plus per-row layout hints. `parts` is what the shown titles include.
pub fn list_rows(
    conn: &Connection,
    spec: &ListSpec,
    parts: crate::meta::TitleParts,
) -> Result<Vec<ListRow>> {
    let dir = if spec.desc { "DESC" } else { "ASC" };
    let (cond, mut values) = spec.where_sql();
    let (with, join, order) = match (spec.sort, spec.collection) {
        (SortKey::Collection, Some(c)) => {
            values.push(rusqlite::types::Value::Integer(c));
            (String::new(), String::new(), format!("(SELECT position FROM collection_items ci WHERE ci.collection_id=? AND ci.gallery_id=g.id) {dir}, g.id {dir}"))
        }
        _ => order_sql(spec.sort, dir),
    };
    let sql = format!(
        "{with}SELECT g.id, g.display_title, g.folder_name, g.title_source, {}, g.site_title_jpn FROM galleries g{join} WHERE {cond} ORDER BY {order}",
        crate::styles::HAS_HIGHLIGHT
    );
    let mut st = conn.prepare_cached(&sql)?;
    // By the Japanese title: by that title alone (the parts shown around it aside), sorted here.
    let by_shown = spec.sort == SortKey::Title && spec.collection.is_none() && parts.japanese;
    let sort_parts = crate::meta::TitleParts {
        japanese: true,
        ..crate::meta::TitleParts::NONE
    };
    let mut shown: Vec<(Vec<u8>, ListRow)> = st
        .query_map(rusqlite::params_from_iter(values), |r| {
            let (title, folder, edited, jpn): (String, String, i64, String) =
                (r.get(1)?, r.get(2)?, r.get(3)?, r.get(5)?);
            let text = parts.shown(&folder, &title, edited != 0, &jpn);
            let em = text_em(&text);
            let key = if by_shown {
                crate::natsort::title_key(&sort_parts.shown(&folder, &title, edited != 0, &jpn))
            } else {
                Vec::new()
            };
            Ok((
                key,
                ListRow {
                    id: r.get(0)?,
                    em,
                    highlighted: r.get::<_, i64>(4)? != 0,
                },
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    if by_shown {
        shown.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.id.cmp(&b.1.id)));
        if spec.desc {
            shown.reverse();
        }
    }
    let mut rows: Vec<ListRow> = shown.into_iter().map(|s| s.1).collect();
    let aside = grouped_aside(conn, spec, rows.iter().map(|r| r.id))?;
    rows.retain(|r| !aside.contains(&r.id));
    if spec.sort == SortKey::Random {
        rows.sort_unstable_by_key(|r| r.id);
        fastrand::Rng::with_seed(spec.seed).shuffle(&mut rows);
    }
    Ok(rows)
}

/// Randomizer options, applied on top of the current list.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct RandomOpts {
    pub unread_only: bool,
    /// Skip galleries opened within this many days (0 = off).
    pub exclude_recent_days: i64,
    /// Favor higher ratings.
    pub weight_rating: bool,
}

/// Draw a random gallery from the list described by `spec`, skipping `exclude`.
pub fn random_pick(
    conn: &Connection,
    spec: &ListSpec,
    opts: &RandomOpts,
    exclude: &std::collections::HashSet<i64>,
    rng: &mut fastrand::Rng,
) -> Result<Option<i64>> {
    let (mut cond, mut values) = spec.where_sql();
    if opts.unread_only {
        let (c, _) = crate::search::conditions(&vec![(
            false,
            crate::search::Term::Status(crate::search::Status::Unread),
        )]);
        cond = format!("{cond} AND {}", c.join(" AND "));
    }
    if opts.exclude_recent_days > 0 {
        cond.push_str(" AND (g.last_read_at IS NULL OR g.last_read_at < ?)");
        values.push(rusqlite::types::Value::Integer(
            crate::now_ms() - opts.exclude_recent_days * 86_400_000,
        ));
    }
    let sql = format!(
        "SELECT g.id, {} FROM galleries g WHERE {cond}",
        crate::search::ANY_RATING
    );
    let mut st = conn.prepare_cached(&sql)?;
    let rows = st.query_map(rusqlite::params_from_iter(values), |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?))
    })?;
    let rows: Vec<(i64, f64)> = rows.collect::<rusqlite::Result<_>>()?;
    let aside = grouped_aside(conn, spec, rows.iter().map(|r| r.0))?;
    let candidates: Vec<(i64, f64)> = rows
        .into_iter()
        .filter(|(id, _)| !exclude.contains(id) && !aside.contains(id))
        // Unrated counts as 1; each star adds weight, so a 5-star is drawn about five times as often.
        .map(|(id, rating)| {
            (
                id,
                if opts.weight_rating {
                    1.0 + rating * 0.8
                } else {
                    1.0
                },
            )
        })
        .collect();
    let total: f64 = candidates.iter().map(|c| c.1).sum();
    if candidates.is_empty() {
        return Ok(None);
    }
    let mut x = rng.f64() * total;
    for (id, w) in &candidates {
        x -= w;
        if x <= 0.0 {
            return Ok(Some(*id));
        }
    }
    Ok(candidates.last().map(|c| c.0))
}

/// A gallery plus what is needed to show its cover.
#[derive(Clone, Debug)]
pub struct Card {
    pub g: GalleryRow,
    pub cover: Option<CoverInfo>,
    /// The site has a newer version of it (internal:newer version).
    pub newer_version: bool,
    /// A newer version of it is in the library too (internal:newer copy): an older copy.
    pub newer_copy: bool,
}

#[derive(Clone, Debug)]
pub struct CoverInfo {
    pub filename: String,
    pub size_bytes: i64,
    pub mtime: i64,
}

pub fn card(conn: &Connection, id: i64) -> Result<Option<Card>> {
    let cols: Vec<String> = GALLERY_COLS
        .split(',')
        .map(|c| format!("g.{}", c.trim()))
        .collect();
    let sql = format!(
        "SELECT {}, p.filename, p.size_bytes, p.mtime,
           EXISTS (SELECT 1 FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE gt.gallery_id=g.id AND t.namespace='internal' AND t.name='newer version'),
           EXISTS (SELECT 1 FROM gallery_tags gt JOIN tags t ON t.id=gt.tag_id WHERE gt.gallery_id=g.id AND t.namespace='internal' AND t.name='newer copy')
         FROM galleries g
         LEFT JOIN pages p ON p.gallery_id=g.id AND p.idx=g.cover_page WHERE g.id=?1",
        cols.join(", ")
    );
    Ok(conn
        .prepare_cached(&sql)?
        .query_row([id], |r| {
            let g = gallery_from_row(r)?;
            // The cover and the marks come after the gallery's own columns, however many those are.
            let n = cols.len();
            let cover = match r.get::<_, Option<String>>(n)? {
                Some(filename) => Some(CoverInfo {
                    filename,
                    size_bytes: r.get(n + 1)?,
                    mtime: r.get(n + 2)?,
                }),
                None => None,
            };
            Ok(Card {
                g,
                cover,
                newer_version: r.get::<_, i64>(n + 3)? != 0,
                newer_copy: r.get::<_, i64>(n + 4)? != 0,
            })
        })
        .optional()?)
}

/// Choose which page is the gallery's cover.
pub fn set_cover(conn: &Connection, gallery_id: i64, page: i64) -> Result<()> {
    conn.execute(
        "UPDATE galleries SET cover_page=?2 WHERE id=?1",
        params![gallery_id, page],
    )?;
    Ok(())
}

/// Record lazily discovered page dimensions.
pub fn set_page_size(conn: &Connection, gallery_id: i64, idx: i64, w: u32, h: u32) -> Result<()> {
    conn.prepare_cached("UPDATE pages SET width=?3, height=?4 WHERE gallery_id=?1 AND idx=?2")?
        .execute(params![gallery_id, idx, w, h])?;
    Ok(())
}

/// Save reading progress and log the page view. Reaching the last page marks
/// the gallery finished; `count_read` adds one to its read count (the reader
/// passes it once per sitting, when the last page is first reached).
pub fn set_progress(
    conn: &Connection,
    gallery_id: i64,
    page: i64,
    finished: bool,
    count_read: bool,
    day: i64,
) -> Result<()> {
    conn.prepare_cached(
        "UPDATE galleries SET last_page=?2, last_read_at=?3, finished=MAX(finished, ?4), read_count=read_count+?5 WHERE id=?1",
    )?
    .execute(params![gallery_id, page, crate::now_ms(), finished as i64, count_read as i64])?;
    conn.prepare_cached(
        "INSERT INTO read_log(day, gallery_id, pages) VALUES (?1, ?2, 1)
         ON CONFLICT(day, gallery_id) DO UPDATE SET pages=pages+1",
    )?
    .execute(params![day, gallery_id])?;
    Ok(())
}

/// Today as days since the Unix epoch (UTC).
pub fn today() -> i64 {
    crate::now_ms().div_euclid(86_400_000)
}

/// What a gallery's linked site says about it: its own titles and a description.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SiteInfo {
    pub title: String,
    pub title_jpn: String,
    pub description: String,
    /// Your own comment on the gallery (not the site's).
    pub comment: String,
    /// When the site's average rating was read (ms; 0 never).
    pub site_rating_at: i64,
    /// The gallery's size on its site in bytes (0 not known).
    pub site_size: i64,
}

pub fn site_info(conn: &Connection, gallery_id: i64) -> Result<SiteInfo> {
    Ok(conn.query_row("SELECT site_title, site_title_jpn, description, user_comment, site_rating_at, site_size FROM galleries WHERE id=?1", [gallery_id], |r| {
        Ok(SiteInfo { title: r.get(0)?, title_jpn: r.get(1)?, description: r.get(2)?, comment: r.get(3)?, site_rating_at: r.get(4)?, site_size: r.get(5)? })
    })?)
}

/// Set your comment on a gallery ("" removes it).
pub fn set_comment(conn: &Connection, gallery_id: i64, text: &str) -> Result<()> {
    conn.execute(
        "UPDATE galleries SET user_comment=?2 WHERE id=?1",
        rusqlite::params![gallery_id, text.trim()],
    )?;
    Ok(())
}
