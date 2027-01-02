//! PandEH's status markers: `internal:` tags worked out from the lookup's queue, the
//! Doubled pages check and the delete queue each time they are shown or searched, so they
//! can never disagree with what those parts of the program know. They show in the details
//! panel beside the stored `internal:` markers (see `crate::internal`) and are searched the same
//! way: `internal:never looked up`, `internal:"lookup review"`, `internal:lookup_review` or `internal:lookupreview`.

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Marker {
    /// No source link, and never queued in the lookup on any site.
    NeverLookedUp,
    /// Waiting in the lookup (to be searched, or its metadata read).
    LookupWaiting,
    /// Waiting for the user in the Lookup view's review.
    LookupReview,
    /// Every site it was searched on found nothing, and none is still busy with it.
    NotFound,
    /// The lookup gave up on it after errors.
    LookupFailed,
    /// Listed by the Dupe Checker: pages in it more than once (Doubled pages).
    DupeChecker,
    /// In the delete queue (Tools → Delete queue).
    MarkedForDeletion,
    /// Noticeably smaller than the linked gallery on its site (under SMALLER_SHARE of its
    /// size): pages missing, or saved resized. Only folders and PandEH's own image
    /// downloads: an archive's size varies too much (resampled or original) to tell.
    SmallerThanSite,
    /// A newer version of a gallery you had, not a new gallery: it took over from an older
    /// copy (which may be deleted since), or an older version of it is still here.
    UpdatedCopy,
    /// In a gallery group: shown with its other copies as one.
    Grouped,
}

/// Below this share of the site's size a copy counts as smaller than on the site (an
/// archive's own overhead and rounding stay well inside it).
pub const SMALLER_SHARE: f64 = 0.9;

/// The setting that turns size comparisons off (a library of scraped images, whose sizes
/// say little): no `internal:smaller than on site`, no warning in the details panel, and an
/// archive download of a gallery here is held as for any other.
pub const IGNORE_SIZES: &str = "ignore_sizes";

impl Marker {
    pub const ALL: [Marker; 10] = [
        Marker::NeverLookedUp,
        Marker::LookupWaiting,
        Marker::LookupReview,
        Marker::NotFound,
        Marker::LookupFailed,
        Marker::DupeChecker,
        Marker::MarkedForDeletion,
        Marker::SmallerThanSite,
        Marker::UpdatedCopy,
        Marker::Grouped,
    ];

    /// The name as shown, after `internal:`.
    pub fn name(self) -> &'static str {
        match self {
            Marker::NeverLookedUp => "never looked up",
            Marker::LookupWaiting => "lookup waiting",
            Marker::LookupReview => "lookup review",
            Marker::NotFound => "not found",
            Marker::LookupFailed => "lookup failed",
            Marker::DupeChecker => "dupe checker",
            Marker::MarkedForDeletion => "marked for deletion",
            Marker::SmallerThanSite => "smaller than on site",
            Marker::UpdatedCopy => "updated copy",
            Marker::Grouped => "grouped",
        }
    }

    /// The one a typed name means: spaces, underscores and case aside ("lookupreview").
    pub fn from_typed(typed: &str) -> Option<Marker> {
        let key = compact(typed);
        Marker::ALL.into_iter().find(|s| compact(s.name()) == key)
    }

    /// SQL for galleries (aliased `g`) that have it.
    pub fn sql(self) -> String {
        let active = "('pending', 'identified', 'review', 'done')";
        match self {
            Marker::NeverLookedUp => "(g.source_url IS NULL AND NOT EXISTS (SELECT 1 FROM gallery_sources s WHERE s.gallery_id=g.id)
                AND NOT EXISTS (SELECT 1 FROM lookup_queue q WHERE q.gallery_id=g.id))"
                .into(),
            Marker::LookupWaiting => "g.id IN (SELECT gallery_id FROM lookup_queue WHERE state IN ('pending', 'identified'))".into(),
            Marker::LookupReview => "g.id IN (SELECT gallery_id FROM lookup_queue WHERE state='review')".into(),
            Marker::LookupFailed => "g.id IN (SELECT gallery_id FROM lookup_queue WHERE state='failed')".into(),
            Marker::NotFound => format!(
                "g.id IN (SELECT gallery_id FROM lookup_queue q WHERE state='none'
                   AND NOT EXISTS (SELECT 1 FROM lookup_queue o WHERE o.gallery_id=q.gallery_id AND o.state IN {active}))"
            ),
            Marker::DupeChecker => format!("(g.id NOT IN ({}) AND ({DOUBLED} OR {}))", crate::internal::HIDDEN_IDS, crate::dupes::IN_SAVED_GROUP),
            Marker::MarkedForDeletion => "g.id IN (SELECT gallery_id FROM delete_queue)".into(),
            Marker::UpdatedCopy => format!(
                "(g.id IN (SELECT gt.gallery_id FROM gallery_tags gt JOIN tags t ON t.id = gt.tag_id WHERE t.namespace = '{ns}' AND t.name = '{carried}')
                  OR g.id IN (SELECT me.gallery_id FROM gallery_chain me JOIN gallery_chain old ON old.first_gid = me.first_gid AND old.gid < me.gid
                              JOIN galleries og ON og.id = old.gallery_id WHERE og.missing = 0))",
                ns = crate::internal::NAMESPACE,
                carried = crate::internal::CARRIED_OVER,
            ),
            Marker::Grouped => "g.id IN (SELECT i.gallery_id FROM gallery_group_items i WHERE EXISTS (SELECT 1 FROM gallery_group_items o
                JOIN galleries og ON og.id=o.gallery_id WHERE o.group_id=i.group_id AND o.gallery_id<>i.gallery_id AND og.missing=0))"
                .into(),
            Marker::SmallerThanSite => format!(
                "(g.site_size > 0 AND g.size_bytes < g.site_size * {SMALLER_SHARE}
                  AND (g.kind = {folder} OR g.id IN (SELECT gt.gallery_id FROM gallery_tags gt JOIN tags t ON t.id = gt.tag_id WHERE t.namespace = '{ns}' AND t.name = '{img}'))
                  AND NOT EXISTS (SELECT 1 FROM settings WHERE key = '{IGNORE_SIZES}' AND value = '1'))",
                folder = crate::scan::KIND_FOLDER,
                ns = crate::internal::NAMESPACE,
                img = crate::internal::IMAGE_DOWNLOAD,
            ),
        }
    }
}

/// Doubled pages found in the gallery's current files, and not marked "not doubled".
const DOUBLED: &str = "EXISTS (SELECT 1 FROM doubles_checked d WHERE d.gallery_id=g.id AND d.fingerprint=g.fingerprint AND d.extra>0
    AND NOT EXISTS (SELECT 1 FROM doubles_ignored i WHERE i.gallery_id=g.id AND i.fingerprint=g.fingerprint))";

/// Lowercase, without spaces and underscores: how typed names are compared.
pub fn compact(s: &str) -> String {
    s.chars()
        .filter(|c| *c != ' ' && *c != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

/// A gallery's status markers, with why where there is more to say (the site, how many
/// doubled pages).
pub fn of(conn: &Connection, gallery_id: i64) -> Result<Vec<(Marker, String)>> {
    let mut out = Vec::new();
    for s in Marker::ALL {
        let hit: bool = conn.query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM galleries g WHERE g.id=?1 AND {})",
                s.sql()
            ),
            [gallery_id],
            |r| r.get(0),
        )?;
        if !hit {
            continue;
        }
        let why = match s {
            Marker::LookupWaiting | Marker::LookupReview | Marker::LookupFailed => {
                let state = match s {
                    Marker::LookupWaiting => "state IN ('pending', 'identified')",
                    Marker::LookupReview => "state='review'",
                    _ => "state='failed'",
                };
                conn.query_row(
                    &format!(
                        "SELECT site FROM lookup_queue WHERE gallery_id=?1 AND {state} LIMIT 1"
                    ),
                    [gallery_id],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
                .map(|site| format!("on {site}"))
                .unwrap_or_default()
            }
            Marker::SmallerThanSite => {
                let (mine, site): (i64, i64) = conn.query_row(
                    "SELECT size_bytes, site_size FROM galleries WHERE id=?1",
                    [gallery_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                let mb = |b: i64| b as f64 / (1u64 << 20) as f64;
                format!(
                    "yours {:.1} MB, the site's {:.1} MB ({:.0}%)",
                    mb(mine),
                    mb(site),
                    mine as f64 * 100.0 / site.max(1) as f64
                )
            }
            Marker::DupeChecker => {
                let mut parts = Vec::new();
                let doubled: bool = conn.query_row(
                    &format!(
                        "SELECT EXISTS (SELECT 1 FROM galleries g WHERE g.id=?1 AND {DOUBLED})"
                    ),
                    [gallery_id],
                    |r| r.get(0),
                )?;
                if doubled {
                    if let Some(n) = conn
                        .query_row(
                            "SELECT extra FROM doubles_checked WHERE gallery_id=?1",
                            [gallery_id],
                            |r| r.get::<_, i64>(0),
                        )
                        .optional()?
                    {
                        parts.push(format!("doubled pages: {n} extra"));
                    }
                }
                if let Some(g) = crate::dupes::saved(conn)?
                    .into_iter()
                    .find(|g| g.ids.contains(&gallery_id))
                {
                    let reasons = if g.reasons.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", g.reasons.join(", "))
                    };
                    parts.push(format!(
                        "duplicate gallery: {} copies{reasons}",
                        g.ids.len()
                    ));
                }
                parts.join("; ")
            }
            _ => String::new(),
        };
        out.push((s, why));
    }
    Ok(out)
}

/// How many galleries have each marker whose name starts with `typed` (compared compactly),
/// for the search box's suggestions.
pub fn counts(conn: &Connection, typed: &str) -> Vec<(Marker, i64)> {
    let key = compact(typed);
    Marker::ALL
        .into_iter()
        .filter(|s| compact(s.name()).starts_with(&key))
        .map(|s| {
            (
                s,
                conn.query_row(
                    &format!(
                        "SELECT COUNT(*) FROM galleries g WHERE g.missing=0 AND {}",
                        s.sql()
                    ),
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_names_and_what_each_finds() {
        assert_eq!(
            Marker::from_typed("lookupreview"),
            Some(Marker::LookupReview)
        );
        assert_eq!(
            Marker::from_typed("Lookup_Review"),
            Some(Marker::LookupReview)
        );
        assert_eq!(
            Marker::from_typed("never looked up"),
            Some(Marker::NeverLookedUp)
        );
        assert_eq!(Marker::from_typed("auto matched"), None);

        let conn = crate::db::open_in_memory().unwrap();
        conn.execute(
            "INSERT INTO roots(name, path, role) VALUES ('r', '/r', 'library')",
            [],
        )
        .unwrap();
        for i in 1..=4 {
            conn.execute(
                "INSERT INTO galleries(id, root_id, path, kind, folder_name, display_title, fingerprint, page_count, size_bytes, mtime, added_at) VALUES (?1, 1, ?2, 0, ?2, ?2, ?3, 10, 0, 0, 0)",
                rusqlite::params![i, format!("g{i}"), format!("fp{i}")],
            )
            .unwrap();
        }
        // 1: never looked up. 2: in review on e-hentai. 3: not found, and marked for deletion. 4: linked.
        conn.execute("INSERT INTO lookup_queue(gallery_id, site, state, queued_at, updated_at) VALUES (2, 'e-hentai', 'review', 1, 1)", []).unwrap();
        conn.execute("INSERT INTO lookup_queue(gallery_id, site, state, queued_at, updated_at) VALUES (3, 'e-hentai', 'none', 1, 1)", []).unwrap();
        conn.execute(
            "INSERT INTO delete_queue(gallery_id, added_at) VALUES (3, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE galleries SET source_url='https://e-hentai.org/g/4/x/' WHERE id=4",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO doubles_checked(gallery_id, fingerprint, extra, sets) VALUES (4, 'fp4', 3, '1,2')", []).unwrap();

        let names = |g: i64| {
            of(&conn, g)
                .unwrap()
                .into_iter()
                .map(|(s, why)| format!("{} {why}", s.name()).trim().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(1), ["never looked up"]);
        assert_eq!(names(2), ["lookup review on e-hentai"]);
        assert_eq!(names(3), ["not found", "marked for deletion"]);
        assert_eq!(names(4), ["dupe checker doubled pages: 3 extra"]);
        // Doubled pages counted for an older version of the files no longer apply.
        conn.execute("UPDATE galleries SET fingerprint='changed' WHERE id=4", [])
            .unwrap();
        assert!(names(4).is_empty());
        assert_eq!(counts(&conn, "lookup").iter().map(|c| c.1).sum::<i64>(), 1);
    }
}
